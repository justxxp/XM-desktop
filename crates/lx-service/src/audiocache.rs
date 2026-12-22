//! Local cache of played audio so a second listen does not hit the network.

use lx_core::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_FILE: u64 = 300 * 1024 * 1024;
const MIN_FILE: u64 = 8 * 1024;
pub(crate) const RANGE_SLICE: u64 = 2 * 1024 * 1024;
/// 和 `userapi::QUALITY_ORDER` 保持一致，缓存挑「最接近的档位」时按这个顺序。
const QUALITY_ORDER: [&str; 11] =
    ["master", "atmos_plus", "atmos", "hires", "flac24bit", "wav", "ape", "flac", "320k", "192k", "128k"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub song_id: String,
    pub quality: String,
    pub mime: String,
    pub size: u64,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub key: String,
    pub path: String,
    pub quality: String,
    pub mime: String,
    pub via: Option<String>,
}

pub struct AudioBody {
    pub status: u16,
    pub mime: String,
    pub total: u64,
    pub start: u64,
    pub end: u64,
    pub bytes: Vec<u8>,
}

pub struct AudioCache {
    dir: PathBuf,
    index: Mutex<HashMap<String, Entry>>,
    inflight: Mutex<HashSet<String>>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn cache_key(song_id: &str, quality: &str) -> String {
    lx_core::util::md5_hex(format!("{song_id}|{quality}"))
}

pub fn sniff_audio(b: &[u8]) -> &'static str {
    if b.len() >= 3 && &b[..3] == b"ID3" {
        return "audio/mpeg";
    }
    if b.len() >= 2 && b[0] == 0xFF && b[1] & 0xE0 == 0xE0 {
        return "audio/mpeg";
    }
    if b.len() >= 4 && &b[..4] == b"fLaC" {
        return "audio/flac";
    }
    if b.len() >= 4 && &b[..4] == b"OggS" {
        return "audio/ogg";
    }
    if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WAVE" {
        return "audio/wav";
    }
    if b.len() >= 12 && &b[4..8] == b"ftyp" {
        return "audio/mp4";
    }
    "application/octet-stream"
}

pub fn parse_range(h: &str, len: u64) -> Option<(u64, u64)> {
    let h = h.trim().strip_prefix("bytes=")?;
    let (a, b) = h.split_once('-')?;
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 || len == 0 {
            return None;
        }
        let start = len.saturating_sub(n);
        return Some((start, len - 1));
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() { len.saturating_sub(1) } else { b.parse::<u64>().ok()?.min(len.saturating_sub(1)) };
    if start > end || start >= len {
        return None;
    }
    Some((start, end))
}

fn referer_for(url: &str) -> String {
    let parsed = lx_core::reqwest::Url::parse(url).ok();
    let host = parsed.as_ref().and_then(|u| u.host_str()).unwrap_or("");
    if host.contains("qq.com") {
        return "https://y.qq.com/".into();
    }
    if host.contains("163.com") || host.contains("126.net") {
        return "https://music.163.com/".into();
    }
    if host.contains("kuwo") {
        return "https://www.kuwo.cn/".into();
    }
    if host.contains("kugou") {
        return "https://www.kugou.com/".into();
    }
    if host.contains("migu") {
        return "https://music.migu.cn/".into();
    }
    parsed.map(|u| format!("{}://{}/", u.scheme(), u.host_str().unwrap_or(""))).unwrap_or_default()
}

fn cacheable_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    (u.starts_with("http://") || u.starts_with("https://"))
        && !u.contains(".m3u8")
        && !u.contains("m3u8?")
        && !u.contains(".mpd")
        && !u.contains("application/vnd.apple.mpegurl")
}

/// `exact = true` 只认完全相同的档位 —— 手动选档走这条：点了母带就不能拿手头的
/// Hi-Res 缓存顶上，宁可去脚本要一次。
/// `exact = false` 保留「档位距离最近」的兜底：按设置档位播放时，手头有接近的缓存
/// 就先播，省一次取链（差一档本地已经有整份音频，没必要重新拉几十兆）。
fn pick_key(want: &str, have: &[(String, String)], exact: bool) -> Option<String> {
    if let Some((_, k)) = have.iter().find(|(q, _)| q == want) {
        return Some(k.clone());
    }
    if exact {
        return None;
    }
    let rank = |q: &str| QUALITY_ORDER.iter().position(|x| *x == q).unwrap_or(99) as i32;
    let w = rank(want);
    have.iter()
        .min_by_key(|(q, _)| {
            let r = rank(q);
            ((r - w).unsigned_abs(), r)
        })
        .map(|(_, k)| k.clone())
}

/// Fetches the first 16 bytes of a link. Ok only if audio-looking bytes arrive
/// within 8 s: an HTTP error, an HTML/JSON error page, or a server that accepts
/// the connection and never answers (some scripts' PHP relays) all fail.
/// Streams (m3u8/mpd) cannot be judged by their first bytes and pass.
pub async fn probe(url: &str) -> Result<()> {
    probe_len(url).await.map(|_| ())
}

/// 同 `probe`，但把整首的字节数带回来（`Content-Range` 的总长，退而求其次用
/// `Content-Length`）。拿不到就返回 0 —— 用它把「脚本说是 Hi-Res、实际给的是
/// flac」这种降级认出来：体积比元数据里那一档小一大截，就不是那一档。
pub async fn probe_len(url: &str) -> Result<u64> {
    if !cacheable_url(url) {
        return Ok(0);
    }
    let fetch = async {
        let mut resp = lx_core::http::client().get(url).header("Accept", "*/*").header("Range", "bytes=0-15").send().await?;
        if !resp.status().is_success() {
            bail!("HTTP {}", resp.status());
        }
        let header_u64 = |name: &str| -> u64 {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit('/').next())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(0)
        };
        let total = match header_u64("content-range") {
            0 => header_u64("content-length"),
            n => n,
        };
        let first = resp.chunk().await?.unwrap_or_default();
        match first.first() {
            None => bail!("empty response"),
            Some(b'<' | b'{' | b'[') => bail!("not audio"),
            Some(_) => Ok(total),
        }
    };
    tokio::time::timeout(Duration::from_secs(8), fetch).await.map_err(|_| anyhow!("no answer in 8 s"))?
}

impl AudioCache {
    pub fn new(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let index: HashMap<String, Entry> =
            std::fs::read(dir.join("index.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Self { dir, index: Mutex::new(index), inflight: Mutex::new(HashSet::new()) })
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(key)
    }

    fn save_index(&self, map: &HashMap<String, Entry>) {
        let tmp = self.dir.join(".index.json.tmp");
        if let Ok(buf) = serde_json::to_vec(map) {
            if std::fs::write(&tmp, buf).is_ok() {
                let _ = std::fs::rename(tmp, self.dir.join("index.json"));
            }
        }
    }

    pub fn lookup(&self, song_id: &str, want: &str, exact: bool) -> Option<Hit> {
        let mut map = self.index.lock().unwrap();
        let have: Vec<(String, String)> = map
            .iter()
            .filter(|(_, e)| e.song_id == song_id)
            .filter(|(k, _)| self.path(k).is_file())
            .map(|(k, e)| (e.quality.clone(), k.clone()))
            .collect();
        let key = pick_key(want, &have, exact)?;
        let path = self.path(&key);
        if !file_is_audio(&path) {
            map.remove(&key);
            let _ = std::fs::remove_file(&path);
            self.save_index(&map);
            return None;
        }
        let hit = {
            let e = map.get_mut(&key)?;
            e.at = now_secs();
            Hit {
                key: key.clone(),
                path: path.to_string_lossy().into_owned(),
                quality: e.quality.clone(),
                mime: e.mime.clone(),
                via: e.via.clone(),
            }
        };
        self.save_index(&map);
        Some(hit)
    }

    pub fn info(&self) -> (u64, u32) {
        let map = self.index.lock().unwrap();
        let bytes: u64 = map.values().map(|e| e.size).sum();
        (bytes, map.len() as u32)
    }

    pub fn drop_key(&self, key: &str) {
        let mut map = self.index.lock().unwrap();
        map.remove(key);
        let _ = std::fs::remove_file(self.path(key));
        self.save_index(&map);
    }

    pub fn clear(&self) {
        self.index.lock().unwrap().clear();
        self.inflight.lock().unwrap().clear();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let _ = std::fs::create_dir_all(&self.dir);
    }

    fn evict(&self, map: &mut HashMap<String, Entry>, extra: u64) {
        let mut total: u64 = map.values().map(|e| e.size).sum::<u64>().saturating_add(extra);
        if total <= MAX_BYTES {
            return;
        }
        let mut order: Vec<(u64, String, u64)> = map.iter().map(|(k, e)| (e.at, k.clone(), e.size)).collect();
        order.sort_by_key(|x| x.0);
        for (_, k, size) in order {
            if total <= MAX_BYTES * 9 / 10 {
                break;
            }
            map.remove(&k);
            let _ = std::fs::remove_file(self.path(&k));
            total = total.saturating_sub(size);
        }
    }

    /// Downloads `url` into the cache. No-op if the song is already stored or the URL is a stream.
    pub async fn save(&self, song_id: &str, quality: &str, url: &str, via: Option<String>) -> Result<()> {
        if !cacheable_url(url) {
            return Ok(());
        }
        let key = cache_key(song_id, quality);
        let path = self.path(&key);
        if path.is_file() && self.index.lock().unwrap().contains_key(&key) {
            if file_is_audio(&path) {
                return Ok(());
            }
            self.drop_key(&key);
        }
        {
            let mut inf = self.inflight.lock().unwrap();
            if !inf.insert(key.clone()) {
                return Ok(());
            }
        }
        let result = self.download(&key, song_id, quality, url, via).await;
        self.inflight.lock().unwrap().remove(&key);
        result
    }

    async fn download(&self, key: &str, song_id: &str, quality: &str, url: &str, via: Option<String>) -> Result<()> {
        let tmp = self.path(key).with_extension("part");
        let referer = referer_for(url);
        let origin = referer.trim_end_matches('/');
        let mut resp = lx_core::http::client()
            .get(url)
            .header("User-Agent", lx_core::http::UA_DESKTOP)
            .header("Accept", "*/*")
            .header("Referer", &referer)
            .header("Origin", origin)
            .timeout(Duration::from_secs(300))
            .send()
            .await?;
        if matches!(resp.status().as_u16(), 401 | 403) {
            resp = lx_core::http::client()
                .get(url)
                .header("User-Agent", lx_core::http::UA_DESKTOP)
                .header("Accept", "*/*")
                .timeout(Duration::from_secs(300))
                .send()
                .await?;
        }
        if !resp.status().is_success() {
            bail!("audio GET {} -> {}", url, resp.status());
        }
        let header_ct = resp.headers().get(lx_core::reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        if resp.content_length().is_some_and(|n| n > MAX_FILE) {
            bail!("audio too large");
        }
        // Stream to disk: a FLAC can be tens of MB, and this runs beside playback.
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut total: u64 = 0;
        let mut mime = "";
        let written: Result<()> = async {
            while let Some(chunk) = resp.chunk().await? {
                if total == 0 {
                    if matches!(chunk.first(), Some(b'<' | b'{')) {
                        bail!("audio response is not audio");
                    }
                    mime = sniff_audio(&chunk);
                    if mime == "application/octet-stream" {
                        if header_ct.starts_with("video/mp4") {
                            mime = "audio/mp4";
                        } else if header_ct.starts_with("audio/") {
                            mime = "audio/mpeg";
                        } else {
                            bail!("unrecognised audio");
                        }
                    }
                }
                total += chunk.len() as u64;
                if total > MAX_FILE {
                    bail!("audio too large");
                }
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            if total < MIN_FILE {
                bail!("audio too small");
            }
            Ok(())
        }
        .await;
        drop(file);
        if let Err(e) = written {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        let dest = self.path(key);
        tokio::fs::rename(&tmp, &dest).await?;
        let entry = Entry { song_id: song_id.into(), quality: quality.into(), mime: mime.into(), size: total, at: now_secs(), via };
        let mut map = self.index.lock().unwrap();
        self.evict(&mut map, total);
        map.insert(key.to_string(), entry);
        self.save_index(&map);
        Ok(())
    }

    pub async fn serve(&self, key: &str, range: Option<&str>, head: bool) -> Result<AudioBody> {
        let (mime, size) = {
            let mut map = self.index.lock().unwrap();
            let e = map.get_mut(key).ok_or_else(|| anyhow!("not cached"))?;
            e.at = now_secs();
            (e.mime.clone(), e.size)
        };
        let path = self.path(key);
        let meta = tokio::fs::metadata(&path).await?;
        let total = meta.len().max(1);
        let (start, end) = match range.and_then(|h| parse_range(h, total)) {
            // The player asks for `bytes=0-` and reads on; answering in slices keeps
            // a whole FLAC from being read into memory per request.
            Some((a, b)) => (a, b.min(a + RANGE_SLICE - 1)),
            None => (0, total - 1),
        };
        let status = if range.is_some() { 206 } else { 200 };
        let bytes = if head {
            Vec::new()
        } else {
            read_slice(&path, start, end).await?
        };
        let _ = size;
        Ok(AudioBody { status, mime, total, start, end, bytes })
    }
}

fn file_is_audio(path: &Path) -> bool {
    let mut buf = [0u8; 16];
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let n = std::io::Read::read(&mut f, &mut buf).unwrap_or(0);
    n > 0 && sniff_audio(&buf[..n]) != "application/octet-stream"
}

async fn read_slice(path: &Path, start: u64, end: u64) -> Result<Vec<u8>> {
    let mut f = tokio::fs::File::open(path).await?;
    f.seek(std::io::SeekFrom::Start(start)).await?;
    let n = (end - start + 1) as usize;
    let mut buf = vec![0u8; n];
    f.read_exact(&mut buf).await?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs() {
        assert_eq!(sniff_audio(b"ID3\x04"), "audio/mpeg");
        assert_eq!(sniff_audio(&[0xFF, 0xFB, 0, 0]), "audio/mpeg");
        assert_eq!(sniff_audio(b"fLaC...."), "audio/flac");
        let mut m4a = vec![0u8; 12];
        m4a[4..8].copy_from_slice(b"ftyp");
        assert_eq!(sniff_audio(&m4a), "audio/mp4");
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=500-", 1000), Some((500, 999)));
        assert_eq!(parse_range("bytes=-10", 1000), Some((990, 999)));
        assert_eq!(parse_range("bytes=5-1", 1000), None);
    }

    #[test]
    fn picks_exact_then_nearest() {
        let have = vec![("128k".into(), "a".into()), ("flac".into(), "b".into())];
        assert_eq!(pick_key("128k", &have, false).as_deref(), Some("a"));
        // 近档兜底：要 320k，手上有 flac（距离 1）就用它
        assert_eq!(pick_key("320k", &have, false).as_deref(), Some("b"));
        // 精确模式：要 320k 但手上没有，就不给（手动选档不能拿别的档位顶）
        assert_eq!(pick_key("320k", &have, true), None);
        // 精确模式命中仍然生效
        assert_eq!(pick_key("flac", &have, true).as_deref(), Some("b"));
    }
}
