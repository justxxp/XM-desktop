//! Writes song info into a downloaded file — pure Rust via lofty, no external tools.
//!
//! Replaces the old external-tool tag path (v0.1.9 and earlier): tags are written
//! entirely in Rust through lofty, so nothing here shells out to ffmpeg
//! (m3u8/mpd), never tags. Lyrics go into ID3v2 USLT / Vorbis LYRICS / MP4 ©lyr
//! depending on the container; the cover replaces any existing front cover.

use lofty::config::{ParsingMode, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::tag::items::Timestamp;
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

/// 平台详情接口能给的扩展元数据：曲目号 / 碟号 / 发行日期 / 流派 / 唱片公司 / 语种 /
/// BPM / 专辑艺人 / 作词作曲 / 副标题 / 简介 / ReplayGain。
///
/// 有就写、没有就跳过；容器不支持某个键时 `insert_text` 会静默返回 false
/// （比如 MP4 没有 TPUB、RIFF INFO 没有 TLAN），无害。
fn apply_meta_tags(tag: &mut Tag, song: &MusicInfo) {
    let txt = |s: &Option<String>| s.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let meta = &song.meta;
    if let Some(t) = meta.track {
        tag.set_track(t);
    }
    if let Some(t) = meta.track_total {
        tag.set_track_total(t);
    }
    if let Some(d) = meta.disc {
        tag.set_disk(d);
    }
    if let Some(date) = txt(&meta.date) {
        // `YYYY-MM-DD` / `YYYY` 都能被 Relaxed 模式吃下；解析失败就当没日期
        if let Ok(Some(ts)) = Timestamp::parse(&mut date.as_bytes(), ParsingMode::Relaxed) {
            tag.set_date(ts);
        }
    }
    if let Some(genre) = txt(&meta.genre) {
        tag.set_genre(genre);
    }
    if let Some(comment) = txt(&meta.comment) {
        tag.set_comment(comment);
    }
    for (key, value) in [
        (ItemKey::Label, txt(&meta.label)),
        (ItemKey::Language, txt(&meta.language)),
        (ItemKey::AlbumArtist, txt(&meta.album_artist)),
        (ItemKey::Composer, txt(&meta.composer)),
        (ItemKey::Lyricist, txt(&meta.lyricist)),
        (ItemKey::TrackSubtitle, txt(&meta.subtitle)),
    ] {
        if let Some(v) = value {
            tag.insert_text(key, v);
        }
    }
    if let Some(bpm) = meta.bpm {
        tag.insert_text(ItemKey::IntegerBpm, bpm.to_string());
    }
    if let Some(gain) = meta.gain_db {
        tag.insert_text(ItemKey::ReplayGainTrackGain, format!("{gain:.2} dB"));
    }
    if let Some(peak) = meta.peak {
        tag.insert_text(ItemKey::ReplayGainTrackPeak, format!("{peak:.6}"));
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

    apply_meta_tags(tag, song);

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
    fn stray_fake_lines_do_not_demote_the_song() {
        // 一行真、一行均分假：整首仍按逐字写，个别假行不管
        let got = to_enhanced_lrc("[00:01.000]<0,200>故<200,900>事<1100,300>的\n[00:02.000]<0,400>如<400,400>果<800,400>呢").unwrap();
        assert!(got.contains("<00:01.000>故<00:01.200>事"), "{got}");
        assert!(got.contains("[00:02.000]<00:02.000>如"), "{got}");
    }

    #[test]
    fn mostly_fake_song_falls_back_to_plain_lrc() {
        // 假逐字过半：整首返回 None，调用方改写普通 LRC
        let real = "[00:01.000]<0,200>真<200,900>逐<1100,300>字";
        let fake = "[00:02.000]<0,400>均<400,400>分<800,400>假";
        let half = format!("{real}\n{fake}\n{fake}");
        assert!(to_enhanced_lrc(&half).is_none(), "3 行里 2 行假 → 整首逐行");
        // 正好一半（2 行 1 假）不降级：严格超过 50% 才算
        assert!(to_enhanced_lrc(&format!("{real}\n{fake}")).is_some());
        // 全假更不用说
        assert!(to_enhanced_lrc("[00:02.880]<0,0>如<0,0>果").is_none());
    }

    #[test]
    fn tag_type_mapping() {
        assert!(matches!(tag_type_for(FileType::Flac), TagType::VorbisComments));
        assert!(matches!(tag_type_for(FileType::Mpeg), TagType::Id3v2));
        assert!(matches!(tag_type_for(FileType::Mp4), TagType::Mp4Ilst));
    }

    #[test]
    fn extra_meta_lands_in_id3() {
        let mut song = MusicInfo::online("tx", "1", "七里香", "周杰伦");
        song.meta.album_name = "七里香".into();
        song.meta.track = Some(2);
        song.meta.track_total = Some(11);
        song.meta.disc = Some(1);
        song.meta.date = Some("2004-08-03".into());
        song.meta.genre = Some("Pop".into());
        song.meta.label = Some("杰威尔音乐有限公司".into());
        song.meta.language = Some("国语".into());
        song.meta.bpm = Some(71);
        song.meta.album_artist = Some("周杰伦".into());
        song.meta.lyricist = Some("方文山".into());
        song.meta.composer = Some("周杰伦".into());
        song.meta.comment = Some("简介".into());
        song.meta.subtitle = Some("Orange Jasmine".into());
        song.meta.gain_db = Some(-9.277);
        song.meta.peak = Some(1.0);

        let mut tag = Tag::new(TagType::Id3v2);
        apply_meta_tags(&mut tag, &song);

        assert_eq!(tag.track(), Some(2));
        assert_eq!(tag.track_total(), Some(11));
        assert_eq!(tag.disk(), Some(1));
        assert_eq!(tag.genre().as_deref(), Some("Pop"));
        assert_eq!(tag.comment().as_deref(), Some("简介"));
        assert!(tag.date().is_some());
        let get = |k: ItemKey| tag.get_string(k).map(str::to_string);
        assert_eq!(get(ItemKey::Label).as_deref(), Some("杰威尔音乐有限公司"));
        assert_eq!(get(ItemKey::Language).as_deref(), Some("国语"));
        assert_eq!(get(ItemKey::AlbumArtist).as_deref(), Some("周杰伦"));
        assert_eq!(get(ItemKey::Lyricist).as_deref(), Some("方文山"));
        assert_eq!(get(ItemKey::Composer).as_deref(), Some("周杰伦"));
        assert_eq!(get(ItemKey::TrackSubtitle).as_deref(), Some("Orange Jasmine"));
        assert_eq!(get(ItemKey::IntegerBpm).as_deref(), Some("71"));
        assert_eq!(get(ItemKey::ReplayGainTrackGain).as_deref(), Some("-9.28 dB"));
    }

    #[test]
    fn missing_meta_writes_nothing() {
        let song = MusicInfo::online("kw", "1", "歌", "人");
        let mut tag = Tag::new(TagType::Id3v2);
        apply_meta_tags(&mut tag, &song);
        assert_eq!(tag.track(), None);
        assert_eq!(tag.genre(), None);
        assert!(tag.items().next().is_none());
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
///
/// 真假逐字按**整首**判：带逐字的行里假逐字超过一半，整首退回普通 LRC（返回 `None`，
/// 调用方改用平台给的行级歌词）；个别行是假的不影响整首，照常转成 A2 —— 只丢那几行
/// 的准确度，比整首退成滚动的体验损失小。
pub fn to_enhanced_lrc(lx: &str) -> Option<String> {
    if !lx.contains('<') {
        return None;
    }
    // 先统计带字级标签的行里，假逐字占多少
    let (mut worded, mut fake) = (0usize, 0usize);
    for raw in lx.lines() {
        let line = raw.trim();
        let Some((stamp, body)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) else { continue };
        if parse_stamp(stamp).is_none() || !body.contains('<') {
            continue;
        }
        worded += 1;
        if word_timing_is_fake(body) {
            fake += 1;
        }
    }
    if worded == 0 {
        return None;
    }
    // 过半（严格超过 50%）是假逐字：整首当逐行歌词处理
    if fake * 2 > worded {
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

/// 取出一行里所有字级标签的 `(offset, dur)`（毫秒），按出现顺序。
fn word_timings(body: &str) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(lt) = rest.find('<') {
        let Some(gt) = rest[lt..].find('>').map(|i| i + lt) else { break };
        let head = &rest[lt + 1..gt];
        let (off, dur) = head.split_once(',').unwrap_or((head, ""));
        out.push((off.trim().parse().unwrap_or(0), dur.trim().parse().unwrap_or(0)));
        rest = &rest[gt + 1..];
    }
    out
}

/// 判断一行里的逐字时间是不是「假」的。三种典型假数据：
///
/// 1. **时长全 0**：酷我给 `<0,0>如<0,0>果`，等于没有发声长度；
/// 2. **时长大量为 0**：一半以上的字没有时长（间隔语义被当成时长用）；
/// 3. **等距均分**：所有字时长完全相同、起始严格等距 —— 平台按「行时长 ÷ 字数」
///    切出来的，真人声不可能每个字一样长（2 个字的行太容易巧合，不判）。
///
/// 判为假的行走普通 LRC，播放器整行滚动。
fn word_timing_is_fake(body: &str) -> bool {
    let t = word_timings(body);
    if t.len() < 2 {
        return false;
    }
    let zero = t.iter().filter(|(_, d)| *d <= 0).count();
    // 全零，或超过一半的字没有时长（间隔语义被当成时长用）
    if zero == t.len() || zero * 2 > t.len() {
        return true;
    }
    let d0 = t[0].1;
    d0 > 0
        && t.len() >= 3
        && t.iter().all(|(_, d)| *d == d0)
        && t.windows(2).all(|w| w[1].0 - w[0].0 == d0)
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


