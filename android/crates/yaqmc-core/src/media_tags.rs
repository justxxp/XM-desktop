//! 下载后写入音频标签：歌名 / 歌手 / 专辑 / 封面 / 歌词。
//!
//! 关键取舍（来自 LX-anz 真机踩坑记录）：
//! - 封面写入单独 try/catch：安卓没有 javax.imageio，封面失败不能连坐歌词与文本标签
//! - 每一步失败都要落日志，不能静默
//! - 歌词按容器写入：MP3 → ID3v2 USLT、FLAC/OGG → Vorbis LYRICS、MP4 → ©lyr

use lofty::config::WriteOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, Tag, TagType};
use std::path::Path;

/// 标签容器：按文件类型选择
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

/// 写标签结果：封面与歌词分开报告，避免一损俱损
#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagWriteResult {
    pub ok: bool,
    pub text_ok: bool,
    pub cover_ok: bool,
    pub lyric_ok: bool,
    pub error: Option<String>,
    pub cover_error: Option<String>,
    pub lyric_error: Option<String>,
}

/// 写封面：FLAC 走 Picture，其它容器同样用 Picture（lofty 会按容器转换）
fn apply_cover(tag: &mut Tag, tag_type: TagType, cover: &[u8], mime: &str) -> Result<(), String> {
    let picture = Picture::new_unchecked(
        PictureType::CoverFront,
        None,
        Some(mime.to_owned()),
        cover.to_vec(),
    );
    match tag_type {
        TagType::VorbisComments => {
            // FLAC/OGG：PICTURE 块
            tag.set_picture(0, picture);
        }
        TagType::Mp4Ilst => {
            tag.set_picture(0, picture);
        }
        TagType::Id3v2 | TagType::Ape | TagType::RiffInfo => {
            tag.set_picture(0, picture);
        }
        _ => {
            tag.set_picture(0, picture);
        }
    }
    Ok(())
}

/// 把歌名/歌手/专辑/歌词写入文件
pub fn write_tags(
    path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    cover: Option<&[u8]>,
    cover_mime: &str,
    lyric: Option<&str>,
) -> TagWriteResult {
    let mut result = TagWriteResult::default();
    let mut tagged = match lofty::read_from_path(path) {
        Ok(tagged) => tagged,
        Err(error) => {
            result.error = Some(format!("无法读取音频：{error}"));
            tracing::error!(target: "download.tags", error = %error, "无法读取下载文件写标签");
            return result;
        }
    };

    if tagged.primary_tag_mut().is_none() && tagged.first_tag_mut().is_none() {
        tagged.insert_tag(Tag::new(tag_type_for(tagged.file_type())));
    }
    let tag_type = tagged
        .primary_tag()
        .map(|tag| tag.tag_type())
        .unwrap_or_else(|| tag_type_for(tagged.file_type()));

    // 1) 文本标签
    {
        let tag = match tagged.primary_tag_mut() {
            Some(tag) => tag,
            None => match tagged.first_tag_mut() {
                Some(tag) => tag,
                None => {
                    result.error = Some("文件没有标签容器".to_owned());
                    return result;
                }
            },
        };
        if !title.is_empty() {
            tag.set_title(title.to_owned());
        }
        if !artist.is_empty() {
            tag.set_artist(artist.to_owned());
        }
        if !album.is_empty() {
            tag.set_album(album.to_owned());
        }
        result.text_ok = true;
    }

    // 2) 歌词（独立容错）
    if let Some(lyric) = lyric.map(str::trim).filter(|value| !value.is_empty()) {
        let written = {
            let tag = if tagged.primary_tag().is_some() {
                tagged.primary_tag_mut()
            } else {
                tagged.first_tag_mut()
            };
            match tag {
                Some(tag) => match tag_type {
                    // lofty 的 ItemKey::Lyrics 会按容器落到 USLT / ©lyr / LYRICS
                    TagType::Mp4Ilst | TagType::VorbisComments => {
                        tag.insert_text(ItemKey::Lyrics, lyric.to_owned())
                    }
                    _ => tag.insert_text(ItemKey::Lyrics, lyric.to_owned()),
                },
                None => false,
            }
        };
        result.lyric_ok = written;
        if !written {
            result.lyric_error = Some("歌词写入失败".to_owned());
            tracing::warn!(target: "download.tags", "歌词写入失败");
        }
    } else {
        result.lyric_ok = true;
    }

    // 3) 封面（独立容错：安卓没有 javax.imageio，失败只丢封面）
    if let Some(bytes) = cover.filter(|bytes| !bytes.is_empty()) {
        let written = {
            let tag = if tagged.primary_tag().is_some() {
                tagged.primary_tag_mut()
            } else {
                tagged.first_tag_mut()
            };
            match tag {
                Some(tag) => apply_cover(tag, tag_type, bytes, cover_mime),
                None => Err("文件没有标签容器".to_owned()),
            }
        };
        match written {
            Ok(()) => result.cover_ok = true,
            Err(error) => {
                result.cover_ok = false;
                result.cover_error = Some(error.clone());
                tracing::warn!(target: "download.tags", error = %error, "封面写入失败（不影响歌词）");
            }
        }
    } else {
        result.cover_ok = true;
    }

    // 4) 落盘
    if let Err(error) = tagged.save_to_path(path, WriteOptions::default()) {
        result.error = Some(format!("标签落盘失败：{error}"));
        tracing::error!(target: "download.tags", error = %error, "标签落盘失败");
        return result;
    }
    result.ok = result.text_ok;
    result
}
