//! Local music: scan a user folder for audio files and serve them to the webview.
//!
//! Two entry points from `Service::call`:
//! * `localDirs`  → the folders this app scans by default (system music folder,
//!   plus the download folder, which lives under it).
//! * `localScan`  → walks the given folders (bounded) and returns one entry per
//!   audio file, tagged through lofty so the list shows real titles/artists.
//!
//! Playback goes through the `lxfile` uri scheme in the Tauri shell, which calls
//! [`file_http`] — the same range logic the audio cache uses, so seeking works.

use crate::audiocache::{parse_range, sniff_audio, AudioBody, RANGE_SLICE};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::prelude::Accessor;
use lx_core::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Extensions we hand to lofty / the webview. Mirrors what the cache can sniff.
const AUDIO_EXT: [&str; 11] = ["mp3", "flac", "m4a", "aac", "wav", "ogg", "oga", "opus", "wma", "ape", "wv"];

/// Hard caps so a stray pick of `C:\` cannot hang the UI.
const MAX_DEPTH: u8 = 6;
const MAX_FILES: usize = 5000;

/// `%USERPROFILE%\Music` — what Explorer calls 音乐.
pub fn music_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Music")
}

fn ext_of(path: &Path) -> Option<String> {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .filter(|e| AUDIO_EXT.contains(&e.as_str()))
}

/// One file → one JSON row. Tags are best-effort: a broken file still lists by
/// its file name so the user can see (and delete) it.
fn row(path: &Path) -> Option<Value> {
    let ext = ext_of(path)?;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut name = stem.clone();
    let mut singer = String::new();
    let mut album = String::new();
    let mut secs = 0u64;
    if let Ok(tagged) = lofty::read_from_path(path) {
        if let Some(t) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            if let Some(ti) = t.title() {
                let ti = ti.trim();
                if !ti.is_empty() {
                    name = ti.to_string();
                }
            }
            if let Some(ar) = t.artist() {
                singer = ar.trim().to_string();
            }
            if let Some(al) = t.album() {
                album = al.trim().to_string();
            }
        }
        secs = tagged.properties().duration().as_secs();
    }
    // "歌手 - 标题" is the usual download layout; split it when the tag was empty.
    if singer.is_empty() {
        if let Some((a, b)) = stem.split_once(" - ") {
            if !a.trim().is_empty() && !b.trim().is_empty() {
                singer = a.trim().to_string();
                name = b.trim().to_string();
            }
        }
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(json!({
        "path": path.to_string_lossy(),
        "name": name,
        "singer": singer,
        "album": album,
        "ext": ext,
        "size": meta.len(),
        "mtime": mtime,
        "duration": secs,
    }))
}

fn walk(dir: &Path, depth: u8, out: &mut Vec<Value>) {
    if out.len() >= MAX_FILES {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= MAX_FILES {
            return;
        }
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            // Skip hidden/system folders and the app's own cache dirs.
            let name = p.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            if name.starts_with('.') || name == "$recycle.bin" || name == "system volume information" {
                continue;
            }
            if depth < MAX_DEPTH {
                walk(&p, depth + 1, out);
            }
        } else if let Some(v) = row(&p) {
            out.push(v);
        }
    }
}

/// Scans the given folders. Returns `{ tracks, dirs: [{ path, exists, count }] }`
/// so the page can show "这个文件夹里没找到音频" per folder.
pub fn scan(dirs: &[String]) -> Value {
    // 下载目录就在 音乐 里面，两处都扫会把同一首歌列两遍，这里按路径去重。
    let mut seen: HashSet<String> = HashSet::new();
    let mut tracks: Vec<Value> = Vec::new();
    let mut info: Vec<Value> = Vec::new();
    for d in dirs {
        let p = PathBuf::from(d);
        let mut found: Vec<Value> = Vec::new();
        if p.is_dir() {
            walk(&p, 0, &mut found);
        }
        let mut kept = 0usize;
        for t in found {
            let key = t.get("path").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            tracks.push(t);
            kept += 1;
        }
        info.push(json!({
            "path": d,
            "exists": p.is_dir(),
            "count": kept,
        }));
    }
    // Newest first within the whole list; the UI groups by folder anyway.
    tracks.sort_by(|a, b| {
        let am = a.get("mtime").and_then(|v| v.as_u64()).unwrap_or(0);
        let bm = b.get("mtime").and_then(|v| v.as_u64()).unwrap_or(0);
        bm.cmp(&am)
    });
    json!({ "tracks": tracks, "dirs": info })
}

/// Serves one local audio file, honouring `Range` like the cache does.
pub async fn file_http(path: &str, range: Option<&str>, head: bool) -> Result<AudioBody> {
    let p = PathBuf::from(path);
    if !p.is_file() {
        return Err(anyhow!("文件不存在"));
    }
    if ext_of(&p).is_none() {
        return Err(anyhow!("不是音频文件"));
    }
    let meta = tokio::fs::metadata(&p).await?;
    let total = meta.len().max(1);
    let (start, end) = match range.and_then(|h| parse_range(h, total)) {
        Some((a, b)) => (a, b.min(a + RANGE_SLICE - 1)),
        None => (0, total - 1),
    };
    let status = if range.is_some() { 206 } else { 200 };
    let mime = {
        let mut buf = vec![0u8; 16];
        use tokio::io::AsyncReadExt;
        let mut f = tokio::fs::File::open(&p).await?;
        let n = f.read(&mut buf).await.unwrap_or(0);
        sniff_audio(&buf[..n]).to_string()
    };
    let bytes = if head {
        Vec::new()
    } else {
        use tokio::io::AsyncSeekExt;
        let mut f = tokio::fs::File::open(&p).await?;
        f.seek(std::io::SeekFrom::Start(start)).await?;
        let n = (end - start + 1) as usize;
        let mut buf = vec![0u8; n];
        use tokio::io::AsyncReadExt;
        f.read_exact(&mut buf).await?;
        buf
    };
    Ok(AudioBody { status, mime, total, start, end, bytes })
}
