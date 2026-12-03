//! Writes song info into a downloaded file.
//!
//! Done through ffmpeg rather than a tag crate: the app already needs ffmpeg for
//! stream sources, it covers mp3 / flac / m4a / ogg with one code path, and it
//! keeps the installer small. When no ffmpeg is around the download still
//! succeeds — it simply has no tags.

use lx_core::{anyhow, MusicInfo, Result};
use std::path::{Path, PathBuf};

/// Everything worth embedding. Empty fields are skipped, not written blank.
struct Meta {
    title: String,
    artist: String,
    album: String,
    lyric: Option<String>,
}

async fn cover_bytes(song: &MusicInfo) -> Option<(Vec<u8>, &'static str)> {
    let url = song.meta.pic_url.as_deref()?;
    let bytes = lx_core::http::get_bytes(url, &[("User-Agent", lx_core::http::UA_DESKTOP), ("Accept", "*/*")])
        .await
        .ok()?;
    if bytes.len() < 512 {
        return None;
    }
    let ext = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if bytes.starts_with(b"RIFF") {
        "webp"
    } else {
        "jpg"
    };
    Some((bytes, ext))
}

/// Rewrites `path` in place with tags (and a cover when one could be fetched).
///
/// The tagged copy is produced next to the original and swapped in only on
/// success: a failed ffmpeg run must never leave the listener with a truncated
/// file where a song used to be.
pub async fn write_tags(ffmpeg: &Path, path: &Path, song: &MusicInfo, ext: &str, lyric: Option<String>) -> Result<()> {
    let meta = Meta {
        title: song.name.clone(),
        artist: song.singer.clone(),
        album: song.meta.album_name.clone(),
        lyric,
    };
    let cover = cover_bytes(song).await;

    let ffmpeg = ffmpeg.to_path_buf();
    let ext_s = ext.to_string();
    let src = path.to_path_buf();
    let out = path.with_file_name(format!(
        ".tag-{}.{}",
        std::process::id(),
        ext
    ));
    let cover_file: Option<PathBuf> = match &cover {
        Some((bytes, ext)) => {
            let p = path.with_file_name(format!(".tag-cover-{}.{}", std::process::id(), ext));
            match tokio::fs::write(&p, bytes).await {
                Ok(_) => Some(p),
                Err(_) => None,
            }
        }
        None => None,
    };

    let out2 = out.clone();
    let cover2 = cover_file.clone();
    let res = tokio::task::spawn_blocking(move || run_ffmpeg(&ffmpeg, &src, &out2, &meta, cover2.as_deref(), &ext_s))
        .await
        .map_err(|e| anyhow!("写标签任务失败：{e}"))?;

    if let Some(c) = &cover_file {
        let _ = tokio::fs::remove_file(c).await;
    }
    match res {
        Ok(()) => {
            tokio::fs::rename(&out, path).await.map_err(|e| {
                let _ = std::fs::remove_file(&out);
                anyhow!("替换原文件失败：{e}")
            })?;
            Ok(())
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&out).await;
            Err(e)
        }
    }
}

fn run_ffmpeg(ffmpeg: &Path, src: &Path, out: &Path, meta: &Meta, cover: Option<&Path>, ext: &str) -> Result<()> {
    let mut cmd = std::process::Command::new(ffmpeg);
    cmd.arg("-hide_banner").arg("-loglevel").arg("error").arg("-nostdin").arg("-y");
    cmd.arg("-i").arg(src);
    if let Some(c) = cover {
        cmd.arg("-i").arg(c);
    }
    cmd.arg("-map").arg("0:a");
    if cover.is_some() {
        cmd.arg("-map").arg("1:v");
    }
    cmd.arg("-c").arg("copy");
    if cover.is_some() {
        // Marks the picture as cover art instead of a video track.
        if matches!(ext, "mp3") {
            cmd.arg("-id3v2_version").arg("3");
        }
        cmd.arg("-disposition:v").arg("attached_pic");
        cmd.arg("-metadata:s:v").arg("title=Album cover");
        cmd.arg("-metadata:s:v").arg("comment=Cover (front)");
    }
    cmd.arg("-metadata").arg(format!("title={}", meta.title));
    if !meta.artist.is_empty() {
        cmd.arg("-metadata").arg(format!("artist={}", meta.artist));
    }
    if !meta.album.is_empty() {
        cmd.arg("-metadata").arg(format!("album={}", meta.album));
    }
    if let Some(l) = &meta.lyric {
        if !l.trim().is_empty() {
            cmd.arg("-metadata").arg(format!("lyrics={l}"));
        }
    }
    cmd.arg("-f").arg(container_for(ext));
    cmd.arg(out);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::piped());
    let res = cmd.output().map_err(|e| anyhow!("无法运行 ffmpeg：{e}"))?;
    if !res.status.success() {
        let err = String::from_utf8_lossy(&res.stderr);
        let tail: Vec<&str> = err.lines().rev().take(2).collect();
        return Err(anyhow!("写标签失败：{}", tail.into_iter().rev().collect::<Vec<_>>().join(" / ")));
    }
    if std::fs::metadata(out).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(anyhow!("写标签后文件为空"));
    }
    Ok(())
}

fn container_for(ext: &str) -> &'static str {
    match ext {
        "flac" => "flac",
        "m4a" | "mp4" => "mp4",
        "ogg" => "ogg",
        "opus" => "opus",
        "wav" => "wav",
        _ => "mp3",
    }
}