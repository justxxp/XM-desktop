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
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::prelude::Accessor;
use lofty::tag::ItemKey;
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

/// 系统的「音乐」文件夹。优先问 known folder（`dirs::audio_dir()` 在 Windows 上走
/// SHGetKnownFolderPath，用户把音乐重定向到 D 盘时会如实返回 D 盘路径）；
/// 拿不到才退回 `%USERPROFILE%\Music`。
pub fn music_dir() -> PathBuf {
    if let Some(p) = dirs::audio_dir() {
        return p;
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Music")
}

/// 同目录同名外挂歌词（很多人把歌词放在歌边上）。
fn sidecar_lyric(path: &Path) -> Option<PathBuf> {
    // 逐字格式排在前：下载器现在同时写 `.lrc`（逐行）和 `.alrc`（Enhanced LRC，
    // 逐字），两个都在时必须先命中逐字那份，否则本地库只剩逐行效果。
    // `.lxlyric` 是旧版留下的文件名，继续读；`.yrc/.qrc/.krc` 是各家客户端导出的。
    for ext in [
        "alrc", "ALRC", "lxlyric", "LXLYRIC", "yrc", "YRC", "qrc", "QRC", "krc", "KRC", "lrc", "LRC", "txt", "TXT",
    ] {
        let mut p = path.to_path_buf();
        p.set_extension(ext);
        if p.is_file() {
            return Some(p);
        }
    }
    None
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
    let mut has_pic = false;
    let mut has_lyric = false;
    if let Ok(tagged) = lofty::read_from_path(path) {
        if let Some(t) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            has_pic = t.pictures().first().is_some();
            has_lyric = t
                .get_string(ItemKey::Lyrics)
                .or_else(|| t.get_string(ItemKey::UnsyncLyrics))
                .map(|x| !x.trim().is_empty())
                .unwrap_or(false);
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
        // 列表里只给布尔位：内嵌封面动辄几百 KB，塞进 5000 行会变成几十 MB
        "hasPic": has_pic,
        "hasLyric": has_lyric || sidecar_lyric(path).is_some(),
    }))
}

/// 封面 data-url 的小 LRU（200 条）：滚动列表时同一首歌不会反复解码。
static PIC_CACHE: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
const PIC_CACHE_MAX: usize = 200;

fn pic_cache_get(key: &str) -> Option<String> {
    let mut g = PIC_CACHE.lock().ok()?;
    if let Some(i) = g.iter().position(|(k, _)| k == key) {
        let v = g.remove(i);
        let out = v.1.clone();
        g.push(v);
        return Some(out);
    }
    None
}

fn pic_cache_put(key: String, val: String) {
    if let Ok(mut g) = PIC_CACHE.lock() {
        g.push((key, val));
        if g.len() > PIC_CACHE_MAX {
            let drop = g.len() - PIC_CACHE_MAX;
            g.drain(0..drop);
        }
    }
}

fn mime_of(pic: &lofty::picture::Picture) -> &'static str {
    use lofty::picture::MimeType;
    match pic.mime_type() {
        Some(MimeType::Png) => "image/png",
        Some(MimeType::Bmp) => "image/bmp",
        Some(MimeType::Gif) => "image/gif",
        Some(MimeType::Tiff) => "image/tiff",
        _ => "image/jpeg",
    }
}

/// 读出内嵌封面（优先 CoverFront），返回 `data:image/...;base64,...`。
pub fn pic_data_url(path: &str) -> Result<Option<String>> {
    if let Some(v) = pic_cache_get(path) {
        return Ok(Some(v));
    }
    let p = PathBuf::from(path);
    if !p.is_file() {
        return Ok(None);
    }
    let Ok(tagged) = lofty::read_from_path(&p) else {
        return Ok(None);
    };
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Ok(None);
    };
    let pics = tag.pictures();
    if pics.is_empty() {
        return Ok(None);
    }
    let pic = pics
        .iter()
        .find(|x| matches!(x.pic_type(), lofty::picture::PictureType::CoverFront))
        .unwrap_or(&pics[0]);
    let b64 = B64.encode(pic.data());
    let url = format!("data:{};base64,{}", mime_of(pic), b64);
    pic_cache_put(path.to_string(), url.clone());
    Ok(Some(url))
}

/// 歌词：先内嵌，再同目录同名 `.lrc/.txt`。
pub fn lyric_text(path: &str) -> Result<Option<String>> {
    let p = PathBuf::from(path);
    if !p.is_file() {
        return Ok(None);
    }
    if let Ok(tagged) = lofty::read_from_path(&p) {
        if let Some(t) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            if let Some(l) = t
                .get_string(ItemKey::Lyrics)
                .or_else(|| t.get_string(ItemKey::UnsyncLyrics))
            {
                let l = l.trim();
                if !l.is_empty() {
                    return Ok(Some(l.to_string()));
                }
            }
        }
    }
    if let Some(sc) = sidecar_lyric(&p) {
        if let Ok(txt) = std::fs::read_to_string(&sc) {
            if !txt.trim().is_empty() {
                return Ok(Some(txt));
            }
        }
    }
    Ok(None)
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
