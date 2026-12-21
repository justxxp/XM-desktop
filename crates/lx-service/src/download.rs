//! User-facing downloads: files the listener keeps.
//!
//! Distinct from `audiocache`, which is a throw-away LRU of what was played
//! (2 GB, no extension, no tags, auto-evicted). A download is a real music file
//! in the listener's folder: named `Track - Artist.ext`, tagged, and never
//! touched by the cache eviction policy.
//!
//! Only plain http(s) links are supported: the body is streamed to `*.part` and
//! renamed when complete. HLS/MPD playlists (m3u8/mpd) are rejected up front —
//! they would need an external ffmpeg, which this app deliberately does not use.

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
    /// Bytes expected (0 until the response header arrives).
    pub total: u64,
    pub done: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created: u64,
    #[serde(default)]
    pub ext: String,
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

    /// Puts a job back to `pending` so it can run again.
    pub fn reset(&self, id: &str) {
        self.canceled.lock().unwrap().remove(id);
        self.update(id, |j| {
            j.state = State::Pending;
            j.done = 0;
            j.total = 0;
            j.error = None;
            j.path = None;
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

/// Sidecar lyric files beside a finished track, both in portable formats:
///
/// * `.lrc` — plain line-level LRC. Every player reads it.
/// * `.alrc` — Enhanced LRC (the LRC A2 extension): `[mm:ss.xx]<mm:ss.xx>字…`,
///   one absolute timestamp per word. Players that understand it show
///   word-by-word (Symfonium, Medoly, KaraFun, Rockbox…); the rest fall back to
///   line display, so the file stays harmless.
///
/// The platform's per-word lyric arrives in the internal LX shape
/// (`[mm:ss.xx]<offset,dur>字`), which no third-party player knows — hence the
/// conversion. Best effort by contract: a lyric that fails to write must not
/// fail the download.
pub fn write_sidecars(track: &Path, lyric: Option<&str>, lxlyric: Option<&str>) {
    let put = |ext: &str, body: Option<&str>| {
        let Some(body) = body.map(str::trim).filter(|s| !s.is_empty()) else { return };
        let path = track.with_extension(ext);
        if let Err(e) = std::fs::write(&path, format!("{body}\n")) {
            eprintln!("lyric sidecar {}: {e}", path.display());
        }
    };
    put("lrc", lyric);
    let alrc = lxlyric.map(str::trim).filter(|s| !s.is_empty()).map(to_enhanced_lrc);
    put("alrc", alrc.as_deref());
}

/// `ms` as `mm:ss.cc` (centiseconds — the shape Enhanced LRC tools emit).
fn ts(ms: u64) -> String {
    let cs = ms / 10;
    format!("{:02}:{:02}.{:02}", cs / 6000, (cs / 100) % 60, cs % 100)
}

/// `[mm:ss.xx]` or `[mm:ss.xxx]` prefix -> (milliseconds, rest). Header lines such
/// as `[ti:…]` return `None` and are copied through untouched.
fn split_lrc_head(line: &str) -> Option<(u64, &str)> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    let inner = &rest[..close];
    let mut it = inner.split(':');
    let mm: u64 = it.next()?.trim().parse().ok()?;
    let sec = it.next()?.trim();
    if it.next().is_some() {
        return None;
    }
    let (secs, frac) = match sec.find(['.', ':']) {
        Some(p) => (&sec[..p], &sec[p + 1..]),
        None => (sec, ""),
    };
    let ss: u64 = secs.trim().parse().ok()?;
    let sub = if frac.is_empty() {
        0
    } else {
        let digits: u64 = frac.trim().parse().ok()?;
        match frac.trim().len() {
            1 => digits * 100,
            2 => digits * 10,
            _ => digits.min(999),
        }
    };
    Some((mm * 60_000 + ss * 1000 + sub, &rest[close + 1..]))
}

/// Internal per-word lyric (LX `[mm:ss.xx]<offset,dur>字…`, offsets relative to
/// the line) -> Enhanced LRC / LRC A2 (`[mm:ss.xx]<mm:ss.xx>字…`, absolute).
///
/// Lines without word tags pass through verbatim, so credit lines and plain LRC
/// mixed into the same file stay readable.
pub fn to_enhanced_lrc(lxlyric: &str) -> String {
    let mut out = String::with_capacity(lxlyric.len() + lxlyric.len() / 4 + 16);
    for raw in lxlyric.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((base, body)) = split_lrc_head(line) else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        // `<offset,dur>文字` 序列；`<` 后面不是 `数字,数字` 的一律当正文
        let mut words: Vec<(u64, &str)> = Vec::new();
        let bytes = body.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            // 只在 ASCII 的 `<` 处切片：逐字节前进时 i 可能落在汉字中间，
            // 那时绝不能用 &body[i..]（会 panic on char boundary）
            if bytes[i] != b'<' {
                i += 1;
                continue;
            }
            let tag = body[i..].strip_prefix('<').and_then(|r| r.find('>').map(|e| (r, e)));
            if let Some((inner, _)) = tag.map(|(r, e)| (&r[..e], e)) {
                let mut it = inner.split(',');
                let off: Option<u64> = it.next().and_then(|v| v.trim().parse().ok());
                let dur: Option<u64> = it.next().and_then(|v| v.trim().parse().ok());
                if let (Some(off), Some(_)) = (off, dur) {
                    let text_at = i + 1 + inner.len() + 1;
                    let next = body[text_at..].find('<').map(|p| text_at + p).unwrap_or(body.len());
                    let text = &body[text_at..next];
                    if !text.is_empty() {
                        words.push((base + off, text));
                    }
                    i = next;
                    continue;
                }
            }
            i += 1;
        }
        if words.is_empty() {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        out.push('[');
        out.push_str(&ts(base));
        out.push(']');
        for (ms, text) in words {
            out.push('<');
            out.push_str(&ts(ms));
            out.push('>');
            out.push_str(text);
        }
        out.push('\n');
    }
    out
}

/// 这个版本不再支持流式源。m3u8/mpd 是一个播放列表（清单 + 一堆小分片），
/// 普通 HTTP 只能下到几百字节的清单文本，写进音乐库就是一个放不响的假文件，
/// 所以这里提前认出来、明确报错，别让用户以为下成功了。
pub fn is_playlist_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.contains(".m3u8") || u.contains("m3u8?") || u.contains(".mpd")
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
    }
}

#[cfg(test)]
mod sidecar_tests {
    use super::*;

    #[test]
    fn lx_to_enhanced_lrc() {
        // 行首 12.570s，行内偏移是相对行首的毫秒
        let lx = "[ti:歌名]\n[00:12.570]<0,250>难<250,300>以<550,370>忘\n[00:20.00]<0,400>第二次";
        let s = to_enhanced_lrc(lx);
        assert_eq!(
            s,
            "[ti:歌名]\n[00:12.57]<00:12.57>难<00:12.82>以<00:13.12>忘\n[00:20.00]<00:20.00>第二次\n"
        );
    }

    #[test]
    fn plain_lines_pass_through() {
        let s = to_enhanced_lrc("作词: 张三\n[00:01.00]普通一行");
        assert_eq!(s, "作词: 张三\n[00:01.00]普通一行\n");
    }

    #[test]
    fn ts_format() {
        assert_eq!(ts(0), "00:00.00");
        assert_eq!(ts(12_570), "00:12.57");
        assert_eq!(ts(3_723_450), "62:03.45");
    }
}
