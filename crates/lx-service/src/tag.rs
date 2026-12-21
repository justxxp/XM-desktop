//! Writes song info into a downloaded file — pure Rust via lofty, no external tools.
//!
//! Replaces the old external-tool tag path (v0.1.9 and earlier): tags are written
//! entirely in Rust through lofty, so nothing here shells out to ffmpeg
//! (m3u8/mpd), never tags. Lyrics go into ID3v2 USLT / Vorbis LYRICS / MP4 ©lyr
//! depending on the container; the cover replaces any existing front cover.

use lofty::config::WriteOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, Tag, TagType};
use lx_core::{anyhow, MusicInfo, Result};
use std::io::Cursor;
use std::path::Path;

/// Cover bytes via the same sniffing as the mobile sibling. The Referer mirrors
/// the audio fetch: some platforms' image CDNs answer 403 without it.
async fn cover_bytes(song: &MusicInfo) -> Option<Vec<u8>> {
    let url = song.meta.pic_url.as_deref()?;
    let referer = crate::download::referer_for(url);
    let bytes = lx_core::http::get_bytes(
        url,
        &[
            ("User-Agent", lx_core::http::UA_DESKTOP),
            ("Accept", "*/*"),
            ("Referer", referer.as_str()),
        ],
    )
    .await
    .ok()?;
    (bytes.len() > 512).then_some(bytes)
}

/// The tag container a file type should carry. AAC (ADTS) cannot hold tags;
/// lofty still accepts an ID3v2 prepended to it, which most players read.
fn tag_type_for(ft: FileType) -> TagType {
    match ft {
        FileType::Flac | FileType::Vorbis | FileType::Opus => TagType::VorbisComments,
        FileType::Mp4 => TagType::Mp4Ilst,
        FileType::Ape | FileType::WavPack => TagType::Ape,
        FileType::Wav => TagType::RiffInfo,
        FileType::Mpeg => TagType::Id3v2,
        _ => TagType::Id3v2,
    }
}

/// Rewrites `path` in place with song tags. Best-effort by contract: the caller
/// treats failure as non-fatal, and inside this function a cover failure only
/// costs the cover — text tags and lyrics still commit.
pub async fn write_tags(
    path: &Path,
    song: &MusicInfo,
    lyric: Option<String>,
    alrc: Option<String>,
) -> Result<()> {
    let mut tagged = lofty::read_from_path(path).map_err(|e| anyhow!("无法读取音频：{e}"))?;

    if tagged.primary_tag_mut().is_none() && tagged.first_tag_mut().is_none() {
        tagged.insert_tag(Tag::new(tag_type_for(tagged.file_type())));
    }
    // 逐段取借用，避免两处可变借用同时存活（E0499）
    let tag = if let Some(t) = tagged.primary_tag_mut() {
        t
    } else if let Some(t) = tagged.first_tag_mut() {
        t
    } else {
        return Err(anyhow!("音频没有可写入的标签容器"));
    };

    tag.set_title(song.name.clone());
    let artist = song.singer.trim();
    if !artist.is_empty() && artist != "未知" {
        tag.set_artist(artist.to_string());
    }
    let album = song.meta.album_name.trim();
    if !album.is_empty() {
        tag.set_album(album.to_string());
    }
    // 有逐字版（增强 LRC）就写它：行时间戳照旧，多出来的是每个字的 <mm:ss.mmm>，
    // 不认 A2 的播放器会忽略行内标签，退化回行级，不会乱码。
    if let Some(lrc) = alrc
        .as_deref()
        .or(lyric.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        // ID3v2 落在 USLT（UnsyncLyrics），FLAC/MP4/OGG 走 LYRICS；两处都写，
        // 不支持的那份 insert_text 会静默返回 false，无害。
        tag.insert_text(ItemKey::Lyrics, lrc.to_string());
        tag.insert_text(ItemKey::UnsyncLyrics, lrc.to_string());
    }

    if let Some(bytes) = cover_bytes(song).await {
        // 封面单独兜底：解析失败只丢封面，不连坐歌词（同手机端教训）
        match Picture::from_reader(&mut Cursor::new(&bytes)) {
            Ok(mut pic) => {
                pic.set_pic_type(PictureType::CoverFront);
                tag.remove_picture_type(PictureType::CoverFront);
                tag.push_picture(pic);
            }
            Err(e) => {
                eprintln!("tag: 封面解析失败，跳过封面：{e}");
            }
        }
    }

    tagged
        .save_to_path(path, WriteOptions::default())
        .map_err(|e| anyhow!("标签写入失败：{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enhanced_lrc_keeps_word_times() {
        // 跟 CyShineMusic 的 LyricBuilder 输出一致：字前有开始时间，字后有结束时间，
        // 相邻字的 start==上一个 end 时省掉那个 start 标签。
        let lx = "[00:01.000]<0,500>故<500,500>事<1000,1000>的\n[00:03.500]<0,500>'";
        let got = to_enhanced_lrc(lx).expect("应转成逐字");
        assert_eq!(
            got,
            "[00:01.000]<00:01.000>故<00:01.500>事<00:02.000>的<00:03.000>\n[00:03.500]<00:03.500>'<00:04.000>"
        );
    }

    #[test]
    fn enhanced_lrc_handles_gap_and_zero_duration() {
        // 有间隔（gap）时会把开始时间也写出来；酷我给 <0,0> 也别 panic
        let got = to_enhanced_lrc("[00:02.880]<0,0>如<912,300>果").unwrap();
        assert_eq!(got, "[00:02.880]<00:02.880>如<00:02.880><00:03.792>果<00:04.092>");
    }

    #[test]
    fn enhanced_lrc_passthrough_and_none() {
        // 没有行内标签就别动，交回普通 LRC
        assert!(to_enhanced_lrc("[00:01.00]只有一行字").is_none());
        // 普通标签原样保留
        let got = to_enhanced_lrc("[ti:标题]\n[00:01.00]<0,300>字").unwrap();
        assert!(got.contains("[ti:标题]"));
    }

    #[test]
    fn tag_type_mapping() {
        assert!(matches!(tag_type_for(FileType::Flac), TagType::VorbisComments));
        assert!(matches!(tag_type_for(FileType::Mpeg), TagType::Id3v2));
        assert!(matches!(tag_type_for(FileType::Mp4), TagType::Mp4Ilst));
    }
}

/// 读文件本身，判断它到底是什么音质 —— 不信脚本说的、也不信下载时选的。
///
/// 有的源会「请求无损、回你 320k」，列表上要是照抄请求值，用户看到的就不是真东西。
/// 这里用已在用的 lofty 读音频属性：无损按位深/采样率分 flac / flac24bit，
/// 有损直接报码率（320k / 192k / 128k ...），探测失败返回 None 让调用方回落。
pub fn detect_quality(path: &Path) -> Option<String> {
    let tagged = lofty::read_from_path(path).ok()?;
    let ft = tagged.file_type();
    let props = tagged.properties();
    let bitrate = props.audio_bitrate().unwrap_or(0);
    let rate = props.sample_rate().unwrap_or(0);
    let depth = props.bit_depth().unwrap_or(0);
    match ft {
        FileType::Flac | FileType::Wav | FileType::Ape | FileType::WavPack | FileType::Aiff => {
            // 24bit 或高于 48kHz 才算 Hi-Res，其余算普通无损（和 QUALITY_ORDER 的两档对齐）
            Some(if depth > 16 || rate > 48_000 { "flac24bit" } else { "flac" }.to_string())
        }
        _ => {
            if bitrate == 0 {
                return None;
            }
            // 吸附到常见档位：ffmpeg 编码的「128k」实测报 130.4k，直接显示 130k 像出错
            let kbps = match bitrate {
                b if b >= 288 => 320,
                b if b >= 224 => 256,
                b if b >= 160 => 192,
                b if b >= 112 => 128,
                _ => 64,
            };
            Some(format!("{kbps}k"))
        }
    }
}

/// 把洛雪的逐字歌词（`[00:01.000]<0,500>故<500,500>事…`）转成**增强 LRC（A2）**，
/// 写法照抄 CyShineMusic 的 `LyricBuilder._toWordTimedLyric`（`lib/core/services/lyric_builder.dart`）：
///
/// * 每个字前面挂**绝对开始时间** `<mm:ss.mmm>`，后面再挂一个**结束时间**——
///   `[00:01.547]<00:01.547>故<00:02.047>事<00:02.547>`；
/// * 当某个字的开始时间正好等于上一字的结束时间，就省掉开始标签（相邻字连读）；
/// * 没有逐字标签的行原样保留（`[ar:]`、`[ti:]` 这类也照旧）。
///
/// 椒盐（Salt Player）的 SPL 解析器就是 LRC/A2 的超集，所以按这个格式写完，
/// 椒盐和 XM 自己的本地歌词都能逐字；不认 A2 的播放器会把 `<…>` 当文本忽略，
/// 退化成行级滚动，不会乱码。
pub fn to_enhanced_lrc(lx: &str) -> Option<String> {
    if !lx.contains('<') {
        return None;
    }
    let mut out = String::with_capacity(lx.len() * 2);
    let mut converted = 0usize;
    for raw in lx.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((stamp, body)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let Some(line_start) = parse_stamp(stamp) else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        if !body.contains('<') {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let mut line_out = format!("[{}]", fmt_stamp(line_start));
        let mut rest = body;
        let mut last_end: Option<u64> = None;
        while let Some(lt) = rest.find('<') {
            let Some(gt) = rest[lt..].find('>').map(|i| i + lt) else {
                break;
            };
            let head = &rest[lt + 1..gt];
            let (off, dur) = head.split_once(',').unwrap_or((head, "0"));
            let off = off.trim().parse::<i64>().unwrap_or(0).max(0) as u64;
            let dur = dur.trim().parse::<i64>().unwrap_or(0).max(0) as u64;
            let after = &rest[gt + 1..];
            let text_end = after.find('<').unwrap_or(after.len());
            let abs_start = line_start.saturating_add(off);
            let abs_end = abs_start.saturating_add(dur);
            if last_end != Some(abs_start) {
                line_out.push_str(&format!("<{}>", fmt_stamp(abs_start)));
            }
            line_out.push_str(&after[..text_end]);
            line_out.push_str(&format!("<{}>", fmt_stamp(abs_end)));
            last_end = Some(abs_end);
            rest = &after[text_end..];
        }
        if last_end.is_none() {
            out.push_str(line);
        } else {
            out.push_str(&line_out);
            if !rest.is_empty() {
                out.push_str(rest);
            }
            converted += 1;
        }
        out.push('\n');
    }
    (converted > 0).then(|| out.trim_end().to_string())
}

/// `[mm:ss.xxx]` / `[mm:ss]` / `[mm:ss:x]` → 毫秒
fn parse_stamp(s: &str) -> Option<u64> {
    let (m, rest) = s.split_once(':')?;
    let minutes: u64 = m.trim().parse().ok()?;
    let (sec, frac) = match rest.split_once(|c: char| c == '.' || c == ':') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let seconds: u64 = sec.trim().parse().ok()?;
    let ms = match frac {
        Some(f) => {
            let digits: String = f.chars().filter(|c| c.is_ascii_digit()).collect();
            let mut v: u64 = digits.parse().ok()?;
            // .5 → 500ms，.05 → 50ms，.005 → 5ms
            for _ in digits.len()..3 {
                v *= 10;
            }
            v
        }
        None => 0,
    };
    Some(minutes * 60_000 + seconds * 1_000 + ms)
}

fn fmt_stamp(ms: u64) -> String {
    let (m, s, r) = (ms / 60_000, (ms / 1_000) % 60, ms % 1_000);
    format!("{m:02}:{s:02}.{r:03}")
}


