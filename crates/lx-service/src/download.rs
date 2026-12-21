//! User-facing downloads: files the listener keeps.
//!
//! Distinct from `audiocache`, which is a throw-away LRU of what was played
//! (2 GB, no extension, no tags, auto-evicted). A download is a real music file
//! in the listener's folder: named `Track - Artist.ext`, tagged, and never
//! touched by the cache eviction policy.
//!
//! Two transports:
//!   * a plain http(s) link -> streamed to `*.part` here, then renamed
//!   * an HLS/MPD playlist  -> handed to ffmpeg (found at runtime, never bundled)

use lx_core::{anyhow, bail, MusicInfo, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// A single download may not exceed this; `flac24bit` of a long track passes 300 MB.
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const MIN_BYTES: u64 = 8 * 1024;
/// Whole-body timeout for one download (the shared client uses 20 s).
const FETCH_TIMEOUT: Duration = Duration::from_secs(900);

/// Two at a time felt fast without tripping platform rate limits; the official
/// desktop ships 3, so that is the default now. Users can dial it 1..=MAX.
pub const DEFAULT_CONCURRENCY: usize = 3;
pub const MAX_CONCURRENCY: usize = 6;

/// How hard to lean on the source. The polite presets exist so a whole playlist
/// can be queued and left overnight: `Real` downloads at roughly the song's own
/// bitrate, so a 4-minute 320k track takes 4 minutes - the same shape of traffic
/// the CDN sees when someone plays it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Pace {
    Fast,
    Gentle,
    Real,
}

impl Default for Pace {
    fn default() -> Self {
        Pace::Fast
    }
}

impl Pace {
    pub fn parse(s: &str) -> Pace {
        match s {
            "gentle" => Pace::Gentle,
            "real" => Pace::Real,
            _ => Pace::Fast,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Pace::Fast => "fast",
            Pace::Gentle => "gentle",
            Pace::Real => "real",
        }
    }

    /// Always 0: rate limiting the bytes does not reduce the number of requests,
    /// which is what a source's throttling actually counts. Kept as a hook in
    /// case a platform ever meters bandwidth, but nothing sets it today.
    pub fn speed(self) -> u64 {
        0
    }

    /// Pause before the next track. This is the knob that matters: a source
    /// throttles *requests per unit time*, so spacing them out — not slowing the
    /// transfer — is what keeps a queued playlist from looking like a scraper.
    ///
    /// `interval_secs` is the song's own length, used by `Real` so the queue ends
    /// up requesting one song per few minutes, exactly like someone listening.
    pub fn gap(self, interval_secs: u32) -> Duration {
        match self {
            Pace::Fast => Duration::from_millis(0),
            // 4-8 s, jittered: a fixed period is its own fingerprint.
            Pace::Gentle => Duration::from_millis(4_000 + now_millis() % 4_001),
            Pace::Real => {
                let base = u64::from(interval_secs.max(60));
                let low = base / 2;
                let spread = base - low;
                Duration::from_secs(low + if spread > 0 { now_millis() % spread } else { 0 })
            }
        }
    }

    /// ffmpeg's own rate limiter; 0 leaves the transfer alone (see `speed`).
    pub fn read_rate(self) -> f32 {
        0.0
    }
}

/// Asked before every chunk so a removed job stops writing promptly.
pub type CancelFlag = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Pending,
    Running,
    Done,
    Failed,
}

/// One row in the downloads page.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub song_id: String,
    pub name: String,
    pub singer: String,
    pub album: String,
    pub source: String,
    pub quality: String,
    pub state: State,
    /// Bytes expected (0 until a response header or ffmpeg output says so).
    pub total: u64,
    pub done: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created: u64,
    #[serde(default)]
    pub ext: String,
    /// Set when the source only offers a stream and ffmpeg is unavailable.
    #[serde(default)]
    pub needs_ffmpeg: bool,
    /// Cover for the list; the file itself embeds it too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pic: Option<String>,
    /// Kept so a failed job can be retried without a fresh search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song: Option<MusicInfo>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Strips what Windows forbids in a file name and caps the length. Trailing dots
/// and spaces are dropped: Explorer cannot create a file called `abc.`.
pub fn safe_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => out.push('_'),
            c if (c as u32) < 0x20 => out.push('_'),
            c => out.push(c),
        }
    }
    let mut name: String = out.trim().trim_end_matches('.').trim().to_string();
    if name.chars().count() > 120 {
        name = name.chars().take(120).collect();
        name = name.trim_end().to_string();
    }
    if name.is_empty() {
        "未命名".into()
    } else {
        name
    }
}

/// `Track - Artist` is the listener's stated preference; the official desktop
/// also offers `Artist - Track` and bare `Track`, so both are honored here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileNameTemplate {
    TitleArtist,
    ArtistTitle,
    Title,
}

impl Default for FileNameTemplate {
    fn default() -> Self {
        Self::TitleArtist
    }
}

impl FileNameTemplate {
    pub fn parse(s: &str) -> Self {
        match s {
            "artist-title" => Self::ArtistTitle,
            "title" => Self::Title,
            _ => Self::TitleArtist,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::TitleArtist => "title-artist",
            Self::ArtistTitle => "artist-title",
            Self::Title => "title",
        }
    }
}

/// The naming pattern a download's file stem follows.
pub fn file_stem(name: &str, singer: &str, template: FileNameTemplate) -> String {
    let n = safe_component(name);
    if template == FileNameTemplate::Title {
        return n;
    }
    let raw = singer.trim();
    if raw.is_empty() || raw == "未知" {
        return n;
    }
    let s = safe_component(raw);
    match template {
        FileNameTemplate::ArtistTitle => safe_component(&format!("{s} - {n}")),
        _ => safe_component(&format!("{n} - {s}")),
    }
}

/// Picks a free `<dir>/<stem>.<ext>`, `(1)`-suffixing on collision.
fn unique_path(dir: &Path, stem: &str, ext: &str, taken: &mut HashSet<String>) -> PathBuf {
    let mut candidate = format!("{stem}.{ext}");
    let mut n = 1;
    loop {
        let p = dir.join(&candidate);
        let key = p.to_string_lossy().to_lowercase();
        if !taken.contains(&key) && !p.exists() {
            taken.insert(key);
            return p;
        }
        candidate = format!("{stem} ({n}).{ext}");
        n += 1;
        if n > 500 {
            let p = dir.join(format!("{stem} ({}).{ext}", now_millis()));
            taken.insert(p.to_string_lossy().to_lowercase());
            return p;
        }
    }
}

/// Extension from sniffed bytes. The mp4 family covers both `.m4a` and plain AAC.
/// "04:29" / "1:02:03" -> seconds. 0 when it cannot be read.
pub fn parse_interval(s: &str) -> u32 {
    let parts: Vec<u32> = s.split(':').filter_map(|p| p.trim().parse().ok()).collect();
    match parts.len() {
        2 => parts[0] * 60 + parts[1],
        3 => parts[0] * 3600 + parts[1] * 60 + parts[2],
        _ => 0,
    }
}

pub fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "audio/flac" => "flac",
        "audio/mp4" => "m4a",
        "audio/ogg" => "ogg",
        "audio/wav" => "wav",
        _ => "mp3",
    }
}

pub fn ext_for_codec(codec: &str) -> &'static str {
    match codec {
        "flac" => "flac",
        "aac" | "alac" => "m4a",
        "opus" => "opus",
        "vorbis" => "ogg",
        _ => "mp3",
    }
}

/// Queue + settings for downloads. All methods are cheap; the network work is
/// driven by `Service` so the queue itself stays testable.
pub struct Downloads {
    /// Where `jobs.json` lives (app data), not the music folder.
    data_dir: PathBuf,
    dir: Mutex<PathBuf>,
    jobs: Mutex<Vec<Job>>,
    /// Lower-cased paths handed out but not yet on disk, so two jobs never pick
    /// the same name while both are still downloading.
    reserved: Mutex<HashSet<String>>,
    canceled: Mutex<HashSet<String>>,
    /// Swappable so a settings change can raise or lower the lane count; old
    /// permits keep working until their download finishes.
    sem: Mutex<Arc<Semaphore>>,
    concurrency_cfg: AtomicUsize,
    file_name: Mutex<FileNameTemplate>,
    /// 对齐官方「跳过已存在文件」：同名完整文件已在下载目录时不再下载，直接标记完成。
    skip_existing: AtomicBool,
    pace: Mutex<Pace>,
    /// Stops the queue from starting new tracks; a track already on the wire
    /// finishes first, so a pause never leaves a half-written file behind.
    paused: std::sync::atomic::AtomicBool,
    seq: AtomicU64,
}

impl Downloads {
    pub fn new(data_dir: PathBuf, default_dir: PathBuf, concurrency: usize) -> Result<Self> {
        std::fs::create_dir_all(&data_dir)?;
        let jobs: Vec<Job> = std::fs::read(data_dir.join("jobs.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Anything mid-flight when the app closed is shown as failed instead of
        // hanging at a frozen progress bar.
        let jobs = jobs
            .into_iter()
            .map(|mut j| {
                if matches!(j.state, State::Running | State::Pending) {
                    j.state = State::Failed;
                    j.error = Some("程序已退出，下载中断".into());
                }
                j
            })
            .collect();
        Ok(Self {
            data_dir,
            dir: Mutex::new(default_dir),
            jobs: Mutex::new(jobs),
            reserved: Mutex::new(HashSet::new()),
            canceled: Mutex::new(HashSet::new()),
            sem: Mutex::new(Arc::new(Semaphore::new(concurrency.max(1)))),
            concurrency_cfg: AtomicUsize::new(concurrency.max(1)),
            file_name: Mutex::new(FileNameTemplate::default()),
            skip_existing: AtomicBool::new(true),
            pace: Mutex::new(Pace::default()),
            paused: std::sync::atomic::AtomicBool::new(false),
            seq: AtomicU64::new(0),
        })
    }

    pub fn pace(&self) -> Pace {
        *self.pace.lock().unwrap()
    }

    pub fn set_pace(&self, pace: Pace) {
        *self.pace.lock().unwrap() = pace;
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.lock().unwrap().clone()
    }

    pub fn set_dir(&self, dir: PathBuf) -> Result<String> {
        std::fs::create_dir_all(&dir).map_err(|e| anyhow!("无法创建目录 {}：{e}", dir.display()))?;
        *self.dir.lock().unwrap() = dir.clone();
        Ok(dir.to_string_lossy().into_owned())
    }

    pub fn list(&self) -> Vec<Job> {
        let mut v = self.jobs.lock().unwrap().clone();
        v.sort_by(|a, b| b.created.cmp(&a.created));
        v
    }

    /// Adds jobs and returns their ids, in the order given. Nothing starts here.
    pub fn enqueue(&self, songs: &[MusicInfo], quality: &str) -> Vec<String> {
        let mut ids = Vec::with_capacity(songs.len());
        let mut guard = self.jobs.lock().unwrap();
        for s in songs {
            let seq = self.seq.fetch_add(1, Ordering::Relaxed);
            let id = format!("{:x}-{}", now_millis(), seq);
            guard.push(Job {
                id: id.clone(),
                song_id: s.meta.song_id.clone(),
                name: s.name.clone(),
                singer: s.singer.clone(),
                album: s.meta.album_name.clone(),
                source: s.source.clone(),
                quality: quality.to_string(),
                state: State::Pending,
                total: 0,
                done: 0,
                path: None,
                error: None,
                created: now_secs(),
                ext: String::new(),
                needs_ffmpeg: false,
                pic: s.meta.pic_url.clone(),
                song: Some(s.clone()),
            });
            ids.push(id);
        }
        drop(guard);
        self.save();
        ids
    }

    pub fn get(&self, id: &str) -> Option<Job> {
        self.jobs.lock().unwrap().iter().find(|j| j.id == id).cloned()
    }

    fn update<F: FnOnce(&mut Job)>(&self, id: &str, f: F) {
        let mut guard = self.jobs.lock().unwrap();
        if let Some(j) = guard.iter_mut().find(|j| j.id == id) {
            f(j);
        }
    }

    pub fn mark_running(&self, id: &str) {
        self.update(id, |j| {
            j.state = State::Running;
            j.error = None;
            j.done = 0;
        });
        self.save();
    }

    pub fn progress(&self, id: &str, done: u64, total: u64) {
        self.update(id, |j| {
            j.done = done;
            if total > 0 {
                j.total = total;
            }
        });
    }

    pub fn succeed(&self, id: &str, path: &Path, ext: &str) {
        self.reserved.lock().unwrap().remove(&path.to_string_lossy().to_lowercase());
        self.update(id, |j| {
            j.state = State::Done;
            j.path = Some(path.to_string_lossy().into_owned());
            j.ext = ext.to_string();
            if j.total == 0 {
                j.total = j.done;
            }
            j.done = j.total;
            j.error = None;
            j.needs_ffmpeg = false;
        });
        self.save();
    }

    pub fn fail(&self, id: &str, err: String) {
        self.update(id, |j| {
            j.state = State::Failed;
            j.error = Some(err);
        });
        self.save();
    }

    pub fn fail_needs_ffmpeg(&self, id: &str, err: String) {
        self.update(id, |j| {
            j.state = State::Failed;
            j.error = Some(err);
            j.needs_ffmpeg = true;
        });
        self.save();
    }

    /// Puts a job back to `pending` so it can run again.
    pub fn reset(&self, id: &str) {
        self.canceled.lock().unwrap().remove(id);
        self.update(id, |j| {
            j.state = State::Pending;
            j.done = 0;
            j.total = 0;
            j.error = None;
            j.path = None;
            j.needs_ffmpeg = false;
        });
        self.save();
    }

    pub fn is_canceled(&self, id: &str) -> bool {
        self.canceled.lock().unwrap().contains(id)
    }

    /// Removes a job. A running one stops at its next chunk and drops its part file.
    pub fn remove(&self, id: &str) -> bool {
        self.canceled.lock().unwrap().insert(id.to_string());
        let mut guard = self.jobs.lock().unwrap();
        let before = guard.len();
        guard.retain(|j| j.id != id);
        let removed = before != guard.len();
        drop(guard);
        if removed {
            self.save();
        }
        removed
    }

    pub fn clear_finished(&self) -> usize {
        let mut guard = self.jobs.lock().unwrap();
        let before = guard.len();
        guard.retain(|j| !matches!(j.state, State::Done | State::Failed));
        let removed = before - guard.len();
        drop(guard);
        if removed > 0 {
            self.save();
        }
        removed
    }

    /// A permit keeps at most N downloads on the wire at once.
    pub fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, std::sync::atomic::Ordering::Relaxed);
    }

    /// 逐首任务的准入。先拿并发名额，再查暂停标志并持名额等待——
    /// 顺序不能反：v0.1.9 的旧实现先查暂停再 acquire，排队中的任务
    /// 早在入队瞬间就通过了暂停检查，暂停后名额一空照样下载（真机复现）。
    /// 拿住名额等待可保恢复时顺序天然有序，也不会突然放出并发洪峰。
    pub async fn permit(&self) -> Result<OwnedSemaphorePermit> {
        let sem = Arc::clone(&*self.sem.lock().unwrap());
        let permit = sem.acquire_owned().await.map_err(|_| anyhow!("下载队列已关闭"))?;
        while self.is_paused() {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        Ok(permit)
    }

    /// 设置并行数（1..=MAX_CONCURRENCY）。重建信号量：调整后新任务走新名额，
    /// 已在下载的旧名额继续用完，瞬时可能略超新上限——对个人使用可接受。
    pub fn set_concurrency(&self, n: usize) {
        let n = n.clamp(1, MAX_CONCURRENCY);
        self.concurrency_cfg.store(n, Ordering::Relaxed);
        *self.sem.lock().unwrap() = Arc::new(Semaphore::new(n));
    }

    pub fn concurrency(&self) -> usize {
        self.concurrency_cfg.load(Ordering::Relaxed)
    }

    pub fn file_name_template(&self) -> FileNameTemplate {
        *self.file_name.lock().unwrap()
    }

    pub fn set_file_name_template(&self, t: FileNameTemplate) {
        *self.file_name.lock().unwrap() = t;
    }

    pub fn skip_existing(&self) -> bool {
        self.skip_existing.load(Ordering::Relaxed)
    }

    pub fn set_skip_existing(&self, v: bool) {
        self.skip_existing.store(v, Ordering::Relaxed);
    }

    /// Hands out the final path for a finished file, honouring the reserved set.
    pub fn reserve_path(&self, stem: &str, ext: &str) -> PathBuf {
        let dir = self.dir();
        let mut taken = self.reserved.lock().unwrap();
        unique_path(&dir, stem, ext, &mut taken)
    }

    pub fn release_path(&self, path: &Path) {
        self.reserved.lock().unwrap().remove(&path.to_string_lossy().to_lowercase());
    }

    /// Convenience for the command layer: a flag that reads this job's state.
    pub fn cancel_flag(self: &Arc<Self>, id: &str) -> CancelFlag {
        let this = Arc::clone(self);
        let id = id.to_string();
        Arc::new(move || this.is_canceled(&id))
    }

    fn save(&self) {
        let jobs = self.jobs.lock().unwrap();
        let tmp = self.data_dir.join(".jobs.json.tmp");
        if let Ok(buf) = serde_json::to_vec(&*jobs) {
            if std::fs::write(&tmp, buf).is_ok() {
                let _ = std::fs::rename(tmp, self.data_dir.join("jobs.json"));
            }
        }
    }

    /// (finished bytes, finished count, active count)
    pub fn stats(&self) -> (u64, u32, u32) {
        let jobs = self.jobs.lock().unwrap();
        let bytes: u64 = jobs.iter().filter(|j| j.state == State::Done).map(|j| j.total).sum();
        let done = jobs.iter().filter(|j| j.state == State::Done).count() as u32;
        let active = jobs
            .iter()
            .filter(|j| matches!(j.state, State::Running | State::Pending))
            .count() as u32;
        (bytes, done, active)
    }
}

/// Streams `url` into `part`, reporting bytes as they arrive, and returns the
/// sniffed mime so the caller can pick an extension.
pub async fn fetch_to_part<F>(url: &str, part: &Path, canceled: &CancelFlag, speed: u64, on_progress: F) -> Result<String>
where
    F: Fn(u64, u64),
{
    let referer = referer_for(url);
    let origin = referer.trim_end_matches('/').to_string();
    let mut resp = lx_core::http::client()
        .get(url)
        .header("User-Agent", lx_core::http::UA_DESKTOP)
        .header("Accept", "*/*")
        .header("Referer", &referer)
        .header("Origin", &origin)
        .timeout(FETCH_TIMEOUT)
        .send()
        .await
        .map_err(|e| anyhow!("连接失败：{e}"))?;
    // Some CDNs answer 403 with a referer but not without it; retry bare.
    if matches!(resp.status().as_u16(), 401 | 403) {
        resp = lx_core::http::client()
            .get(url)
            .header("User-Agent", lx_core::http::UA_DESKTOP)
            .header("Accept", "*/*")
            .timeout(FETCH_TIMEOUT)
            .send()
            .await
            .map_err(|e| anyhow!("连接失败：{e}"))?;
    }
    if !resp.status().is_success() {
        bail!("服务器返回 HTTP {}", resp.status());
    }
    let header_ct = resp
        .headers()
        .get(lx_core::reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if resp.content_length().is_some_and(|n| n > MAX_BYTES) {
        bail!("文件超过 1 GB，已跳过");
    }
    let total = resp.content_length().unwrap_or(0);
    let mut file = tokio::fs::File::create(part).await?;
    let started = Instant::now();
    let mut done: u64 = 0;
    let mut mime = String::from("audio/mpeg");
    let mut first = true;
    loop {
        if (*canceled)() {
            drop(file);
            let _ = tokio::fs::remove_file(part).await;
            bail!("已取消");
        }
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(part).await;
                return Err(anyhow!("下载中断：{e}"));
            }
        };
        if first {
            first = false;
            match chunk.first() {
                None => bail!("服务器返回了空响应"),
                Some(b'<' | b'{' | b'[') => {
                    let _ = tokio::fs::remove_file(part).await;
                    bail!("链接返回的不是音频（可能是错误页）");
                }
                Some(_) => {
                    mime = crate::audiocache::sniff_audio(&chunk).to_string();
                    if mime == "application/octet-stream" {
                        mime = if header_ct.starts_with("video/mp4") || header_ct.starts_with("audio/mp4") {
                            "audio/mp4".into()
                        } else {
                            "audio/mpeg".into()
                        };
                    }
                }
            }
        }
        done += chunk.len() as u64;
        if done > MAX_BYTES {
            drop(file);
            let _ = tokio::fs::remove_file(part).await;
            bail!("文件超过 1 GB，已跳过");
        }
        file.write_all(&chunk).await?;
        // Hold the transfer to `speed` bytes/s by sleeping the difference between
        // what the rate allows and the time already spent. 0 disables it.
        if speed > 0 {
            let target = Duration::from_millis(done.saturating_mul(1000) / speed);
            let elapsed = started.elapsed();
            if target > elapsed {
                tokio::time::sleep(target - elapsed).await;
            }
        }
        on_progress(done, total);
    }
    file.flush().await?;
    drop(file);
    if done < MIN_BYTES {
        let _ = tokio::fs::remove_file(part).await;
        bail!("文件过小（{done} 字节），可能不是有效音频");
    }
    Ok(mime)
}

/// The platform referer a CDN expects; mirrors the playback cache.
pub fn referer_for(url: &str) -> String {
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

/// True for playlists the plain fetcher cannot handle.
pub fn is_stream(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.contains(".m3u8") || u.contains("m3u8?") || u.contains(".mpd") || u.contains("application/vnd.apple.mpegurl")
}

/// Where an ffmpeg binary may live, in priority order. Never bundled: the app
/// stays a small download, and a missing ffmpeg only disables stream sources.
pub fn find_ffmpeg(extra: Option<&str>) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = extra {
        let p = p.trim();
        if !p.is_empty() {
            let pb = PathBuf::from(p);
            candidates.push(if pb.is_dir() { pb.join(exe) } else { pb });
        }
    }
    // Next to the app binary (install dir, or target/debug while developing).
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join(exe));
            candidates.push(dir.join("ffmpeg").join(exe));
            candidates.push(dir.join("tools").join("ffmpeg").join("bin").join(exe));
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        // 云析 ships one here; picking it up saves the listener a download.
        candidates.push(PathBuf::from(&home).join(".yunx-desktop").join("tools").join("ffmpeg").join("bin").join(exe));
        candidates.push(PathBuf::from(&home).join("ffmpeg").join("bin").join(exe));
        candidates.push(PathBuf::from(&home).join("scoop").join("shims").join(exe));
    }
    if let Some(c) = candidates.into_iter().find(|c| c.is_file()) {
        return Some(c);
    }
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var).map(|d| d.join(exe)).find(|c| c.is_file())
}

fn sibling(bin: &Path, name: &str) -> Option<PathBuf> {
    let dir = bin.parent()?;
    let p = dir.join(name);
    p.is_file().then_some(p)
}

/// Asks ffprobe for the audio codec so the container extension matches the bytes.
/// Uses std::process on a blocking pool: no extra tokio features, and ffmpeg is
/// an external tool either way.
pub async fn probe_codec(ffmpeg: &Path, url: &str) -> Result<String> {
    let name = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
    let probe = sibling(ffmpeg, name).or_else(|| sibling(ffmpeg, "ffprobe")).ok_or_else(|| anyhow!("找不到 ffprobe"))?;
    let referer = referer_for(url);
    let args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-select_streams".into(),
        "a:0".into(),
        "-show_entries".into(),
        "stream=codec_name".into(),
        "-of".into(),
        "default=nw=1:nk=1".into(),
        "-user_agent".into(),
        lx_core::http::UA_DESKTOP.into(),
        "-headers".into(),
        format!("Referer: {referer}"),
        url.to_string(),
    ];
    let job = tokio::task::spawn_blocking(move || {
        std::process::Command::new(&probe)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .output()
    });
    let out = tokio::time::timeout(Duration::from_secs(45), job)
        .await
        .map_err(|_| anyhow!("探测流格式超时"))?
        .map_err(|e| anyhow!("探测任务失败：{e}"))?
        .map_err(|e| anyhow!("无法运行 ffprobe：{e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_ascii_lowercase();
    let codec = text.lines().next().unwrap_or("").trim().to_string();
    if codec.is_empty() {
        bail!("无法识别流格式");
    }
    Ok(codec)
}

/// Pulls an HLS/DASH playlist down through ffmpeg. `-c:a copy` keeps the original
/// bitstream (no re-encode), which is what a lossless source needs.
///
/// ffmpeg exposes no cheap byte counter, so progress is the growing output file.
/// Cancelling drops the file at once; the child notices when its next write fails.
pub async fn fetch_stream<F>(
    ffmpeg: &Path,
    url: &str,
    out: &Path,
    codec: &str,
    rate: f32,
    canceled: &CancelFlag,
    on_progress: F,
) -> Result<()>
where
    F: Fn(u64, u64),
{
    let referer = referer_for(url);
    let fmt = match codec {
        "aac" | "alac" => "mp4",
        "flac" => "flac",
        "opus" | "vorbis" => "ogg",
        _ => "mp3",
    };
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-user_agent".into(),
        lx_core::http::UA_DESKTOP.into(),
        "-headers".into(),
        format!("Referer: {referer}"),
    ];
    if rate > 0.0 {
        // ffmpeg's own throttle: 1.0 = read at realtime, the way a player would.
        args.push("-readrate".into());
        args.push(format!("{rate:.2}"));
    }
    args.extend([
        "-i".into(),
        url.to_string(),
        "-vn".into(),
        "-c:a".into(),
        "copy".into(),
        "-f".into(),
        fmt.into(),
        out.to_string_lossy().into_owned(),
    ]);
    let bin = ffmpeg.to_path_buf();
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let res = std::process::Command::new(&bin)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output();
        let _ = tx.send(res);
    });
    let out_res = loop {
        tokio::time::sleep(Duration::from_millis(700)).await;
        if (*canceled)() {
            let _ = tokio::fs::remove_file(out).await;
            bail!("已取消");
        }
        let size = tokio::fs::metadata(out).await.map(|m| m.len()).unwrap_or(0);
        on_progress(size, 0);
        match rx.try_recv() {
            Ok(res) => break res.map_err(|e| anyhow!("无法运行 ffmpeg：{e}"))?,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => continue,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => bail!("ffmpeg 任务中断"),
        }
    };
    if !out_res.status.success() {
        let _ = tokio::fs::remove_file(out).await;
        let err = String::from_utf8_lossy(&out_res.stderr).into_owned();
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        let msg = tail.into_iter().rev().collect::<Vec<_>>().join(" / ");
        bail!("ffmpeg 合并失败：{msg}");
    }
    let size = tokio::fs::metadata(out).await.map(|m| m.len()).unwrap_or(0);
    if size < MIN_BYTES {
        let _ = tokio::fs::remove_file(out).await;
        bail!("ffmpeg 输出为空");
    }
    on_progress(size, size);
    Ok(())
}

/// `%USERPROFILE%\Music\XM`, matching what Explorer calls 音乐.
pub fn default_music_dir() -> PathBuf {
    // 跟随系统「音乐」文件夹（Windows 上用户常把它重定向到 D 盘，
    // dirs::audio_dir() 走 known folder，能拿到重定向后的真实位置）。
    if let Some(p) = dirs::audio_dir() {
        return p.join("XM");
    }
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Music").join("XM")
}

pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    total += m.len();
                }
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitises_windows_names() {
        assert_eq!(safe_component("a/b:c*d?e\"f<g>h|i"), "a_b_c_d_e_f_g_h_i");
        assert_eq!(safe_component("  name.  "), "name");
        assert_eq!(safe_component(""), "未命名");
        assert_eq!(file_stem("晴天", "周杰伦", FileNameTemplate::TitleArtist), "晴天 - 周杰伦");
        assert_eq!(file_stem("晴天", "周杰伦", FileNameTemplate::ArtistTitle), "周杰伦 - 晴天");
        assert_eq!(file_stem("晴天", "周杰伦", FileNameTemplate::Title), "晴天");
        assert_eq!(file_stem("晴天", "", FileNameTemplate::ArtistTitle), "晴天");
    }

    #[test]
    fn unique_names() {
        let dir = std::env::temp_dir().join("lx-dl-test");
        std::fs::create_dir_all(&dir).unwrap();
        let mut taken = HashSet::new();
        let a = unique_path(&dir, "song", "mp3", &mut taken);
        let b = unique_path(&dir, "song", "mp3", &mut taken);
        assert_ne!(a, b);
        assert!(a.to_string_lossy().ends_with("song.mp3"));
        assert!(b.to_string_lossy().ends_with("song (1).mp3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ext_mapping() {
        assert_eq!(ext_for_mime("audio/flac"), "flac");
        assert_eq!(ext_for_mime("audio/mp4"), "m4a");
        assert_eq!(ext_for_mime("audio/mpeg"), "mp3");
        assert_eq!(ext_for_codec("aac"), "m4a");
        assert_eq!(ext_for_codec("flac"), "flac");
    }

    #[test]
    fn stream_detection() {
        assert!(is_stream("https://x/y.m3u8?token=1"));
        assert!(is_stream("https://x/y.mpd"));
        assert!(!is_stream("https://x/y.mp3"));
    }
}
