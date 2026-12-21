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
pub async fn write_tags(path: &Path, song: &MusicInfo, lyric: Option<String>) -> Result<()> {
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
    if let Some(lrc) = lyric.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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
    fn tag_type_mapping() {
        assert!(matches!(tag_type_for(FileType::Flac), TagType::VorbisComments));
        assert!(matches!(tag_type_for(FileType::Mpeg), TagType::Id3v2));
        assert!(matches!(tag_type_for(FileType::Mp4), TagType::Mp4Ilst));
    }
}
