//! Local cache of played audio so a second listen does not hit the network.

use lx_core::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// 缓存总量上限的默认值（用户可在设置里 500 MB – 10 GB 之间调）
pub const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MIN_MAX_BYTES: u64 = 500 * 1024 * 1024;
pub const MAX_MAX_BYTES: u64 = 10 * 1024 * 1024 * 1024;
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
    /// 总量上限（字节）。超过就按最久没听的往下删。
    max: std::sync::atomic::AtomicU64,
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

/// 把链接开头那段拉下来，交给 `tag::detect_quality` 读文件头 —— 脚本说是什么
/// 不算数，文件自己说是什么才算。抓不到、认不出就返回 None，由调用方回落。
///
/// 取 256 KB：FLAC 的 STREAMINFO 在最前面几行，MP3 前面可能压着几百 KB 的封面，
/// 这个量够跳过 ID3 摸到第一帧。m4a 的 moov 有时在文件末尾，那种抓不到属正常。
pub async fn sniff_url(url: &str) -> Option<String> {
    if !cacheable_url(url) {
        return None;
    }
    let fetch = async {
        let resp = lx_core::http::client()
            .get(url)
            .header("Accept", "*/*")
            // 只要文件头：STREAMINFO / 首帧头都在前几 KB。以前取 256 KB 且整块读完，
            // 大文件首包慢时会顶到 10 s 超时，播放侧就等不到真档位、只能显示声明档。
            .header("Range", "bytes=0-16383")
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.bytes().await.ok()
    };
    let bytes = tokio::time::timeout(Duration::from_secs(10), fetch).await.ok()??;
    if bytes.len() < 2048 {
        return None;
    }
    quality_from_head(&bytes)
}

/// 从开头的字节直接判档，不落盘、也不要求文件完整。
///
/// 不借 lofty 是对着实测调出来的：截断的 mp3 交给它算码率会报成 64k（它按文件
/// 长度除时长），可头一帧明明写着 320k。所以 flac 读 STREAMINFO、mp3 读第一帧头，
/// 都是定长结构，读得越少越不容易被截断带偏。
pub fn quality_from_head(b: &[u8]) -> Option<String> {
    match sniff_audio(b) {
        "audio/flac" => {
            let (rate, bits) = flac_stream_info(b)?;
            Some(if bits > 16 || rate > 48_000 { "flac24bit" } else { "flac" }.to_string())
        }
        "audio/mpeg" => {
            let kbps = mp3_kbps(b)?;
            Some(kbps_label(kbps))
        }
        // OGG 一定是 Vorbis/Opus，都是有损：有些平台的「母带/全景声」就返回这么个
        // 8MB 的 ogg。具体码率要拿总长和时长算，这里先只报「有损」。
        "audio/ogg" => Some("ogg".to_string()),
        _ => None,
    }
}

/// 链接自己就把话说清楚了：路径以 .ogg/.opus 结尾的就是有损，不用下载也不必探体积。
pub fn url_is_ogg(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_lowercase();
    path.ends_with(".ogg") || path.ends_with(".opus")
}

/// 码率吸附到常见档位：编码器实测 130.4k 直接显示像出错，统一报 128K。
pub fn kbps_label(kbps: u32) -> String {
    let n = match kbps {
        // 平均码率不是标称值：320K 的 ogg 实测算出来常在 280~300 之间
        k if k >= 280 => 320,
        k if k >= 224 => 256,
        k if k >= 160 => 192,
        k if k >= 112 => 128,
        _ => 64,
    };
    format!("{n}k")
}

/// FLAC 的 STREAMINFO：采样率 20 bit、位深 5 bit(+1)，位置固定在开头 34 行。
fn flac_stream_info(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 42 || &b[..4] != b"fLaC" || b[4] & 0x7F != 0 {
        return None;
    }
    let s = &b[8..42];
    // 20 bit 采样率 + 3 bit 声道 + 5 bit 位深，正好并成 28 bit，跨在 s[12]/s[13] 上
    let rate = ((s[10] as u32) << 12) | ((s[11] as u32) << 4) | ((s[12] as u32) >> 4);
    let bits = ((((s[12] as u32) & 0x01) << 4) | ((s[13] as u32) >> 4)) + 1;
    (rate > 0 && (8..=32).contains(&bits)).then_some((rate, bits))
}

/// MP3 第一帧头里的码率（kbps）。先跳过 ID3v2（封面可能几百 KB），再逐字节找同步字。
fn mp3_kbps(b: &[u8]) -> Option<u32> {
    let start = if b.len() >= 10 && &b[..3] == b"ID3" {
        let sz = ((b[6] as usize & 0x7F) << 21)
            | ((b[7] as usize & 0x7F) << 14)
            | ((b[8] as usize & 0x7F) << 7)
            | (b[9] as usize & 0x7F);
        10 + sz
    } else {
        0
    };
    const V1L3: [u32; 16] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0];
    const V2L3: [u32; 16] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0];
    let mut i = start;
    while i + 4 <= b.len() {
        let (h0, h1, h2) = (b[i], b[i + 1], b[i + 2]);
        if h0 == 0xFF && h1 & 0xE0 == 0xE0 {
            let ver = (h1 >> 3) & 0x03; // 3 = MPEG1
            let layer = (h1 >> 1) & 0x03; // 1 = Layer III
            let br = (h2 >> 4) & 0x0F;
            let sr = (h2 >> 2) & 0x03;
            if layer == 1 && br != 0 && br != 15 && sr != 3 {
                let table = if ver == 3 { &V1L3 } else { &V2L3 };
                let kbps = table[br as usize];
                if kbps > 0 {
                    return Some(kbps);
                }
            }
        }
        i += 1;
    }
    None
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
        Ok(Self {
            dir,
            index: Mutex::new(index),
            inflight: Mutex::new(HashSet::new()),
            max: std::sync::atomic::AtomicU64::new(DEFAULT_MAX_BYTES),
        })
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

    /// 当前上限（字节）
    pub fn limit(&self) -> u64 {
        self.max.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 改上限：立刻按新上限清一次，超出的（最久没听的）当场删掉
    pub fn set_limit(&self, bytes: u64) {
        let v = bytes.clamp(MIN_MAX_BYTES, MAX_MAX_BYTES);
        self.max.store(v, std::sync::atomic::Ordering::Relaxed);
        let mut map = self.index.lock().unwrap();
        self.evict(&mut map, 0);
        self.save_index(&map);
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
        let max = self.limit();
        let mut total: u64 = map.values().map(|e| e.size).sum::<u64>().saturating_add(extra);
        if total <= max {
            return;
        }
        let mut order: Vec<(u64, String, u64)> = map.iter().map(|(k, e)| (e.at, k.clone(), e.size)).collect();
        order.sort_by_key(|x| x.0);
        for (_, k, size) in order {
            if total <= max * 9 / 10 {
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
    fn limit_clamps_to_ui_range() {
        let dir = std::env::temp_dir().join(format!("xm-cache-test-{}", now_secs()));
        let c = AudioCache::new(dir.clone()).unwrap();
        // 设置页滑杆是 500 MB – 10 GB，越界的值必须夹回来
        assert_eq!(c.limit(), DEFAULT_MAX_BYTES);
        c.set_limit(100 * 1024 * 1024);
        assert_eq!(c.limit(), MIN_MAX_BYTES);
        c.set_limit(99 * 1024 * 1024 * 1024);
        assert_eq!(c.limit(), MAX_MAX_BYTES);
        c.set_limit(3 * 1024 * 1024 * 1024);
        assert_eq!(c.limit(), 3 * 1024 * 1024 * 1024);
        let _ = std::fs::remove_dir_all(dir);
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

#[cfg(test)]
mod head_tests {
    use super::*;

    /// 造一个只有开头的 flac：`fLaC` + STREAMINFO，写进采样率与位深。
    fn flac_head(rate: u32, bits: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"fLaC");
        b.extend_from_slice(&[0x80, 0x00, 0x00, 34]); // last block, type 0, len 34
        let mut s = [0u8; 34];
        s[10] = (rate >> 12) as u8;
        s[11] = (rate >> 4) as u8;
        s[12] = (((rate & 0x0F) as u8) << 4) | (((2 - 1) & 0x07) << 1) | (((bits - 1) >> 4) as u8 & 0x01);
        s[13] = (((bits - 1) & 0x0F) as u8) << 4;
        b.extend_from_slice(&s);
        b
    }

    #[test]
    fn flac_head_reads_rate_and_depth() {
        assert_eq!(quality_from_head(&flac_head(96_000, 24)).as_deref(), Some("flac24bit"));
        assert_eq!(quality_from_head(&flac_head(192_000, 24)).as_deref(), Some("flac24bit"));
        assert_eq!(quality_from_head(&flac_head(44_100, 16)).as_deref(), Some("flac"));
        // 16bit 但高于 48k 也算 Hi-Res，和本地文件判档口径一致
        assert_eq!(quality_from_head(&flac_head(96_000, 16)).as_deref(), Some("flac24bit"));
    }

    #[test]
    fn mp3_head_reads_frame_bitrate() {
        let mut b = vec![0xFF, 0xFB, 0xE0, 0x00]; // MPEG1 Layer III, 320 kbps, 44.1 kHz
        b.extend_from_slice(&[0u8; 512]);
        assert_eq!(quality_from_head(&b).as_deref(), Some("320k"));

        let mut low = vec![0xFF, 0xFB, 0x90, 0x00]; // MPEG1 Layer III, 128 kbps
        low.extend_from_slice(&[0u8; 512]);
        assert_eq!(quality_from_head(&low).as_deref(), Some("128k"));
    }

    /// 前面压着 ID3 封面时也要能摸到第一帧。
    #[test]
    fn mp3_head_skips_id3_cover() {
        let mut b = Vec::new();
        b.extend_from_slice(b"ID3");
        b.extend_from_slice(&[4, 0, 0]); // 版本
        let cover = 300usize;
        b.extend_from_slice(&[0, 0, (cover >> 7) as u8, (cover & 0x7F) as u8]); // syncsafe size
        b.extend(std::iter::repeat(0u8).take(cover));
        b.extend_from_slice(&[0xFF, 0xFB, 0xE0, 0x00]);
        b.extend_from_slice(&[0u8; 512]);
        assert_eq!(quality_from_head(&b).as_deref(), Some("320k"));
    }

    #[test]
    fn unknown_head_gives_none() {
        assert_eq!(quality_from_head(b"<html>not audio"), None);
    }
}
