//! One `call(cmd, args)` entry point used by both the Tauri app and the dev bridge.

pub mod audiocache;
pub mod download;
pub mod local;
pub mod tag;
mod store;
pub mod userapi;

use crate::audiocache::AudioCache;
use lx_core::{anyhow, bail, MusicInfo, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use audiocache::AudioBody;
pub use store::Store;
pub use userapi::UserApis;

pub const SOURCES: [&str; 5] = ["kw", "kg", "tx", "wy", "mg"];
/// Per quality on the preferred source. Some scripts take ~15 s to answer for QQ,
/// so 20 s leaves room without letting a dead source hold playback for long.
const PRIMARY_TIMEOUT: Duration = Duration::from_secs(20);
/// For each other source, all qualities and the link check together.
const FALLBACK_BUDGET: Duration = Duration::from_secs(15);

struct Pick {
    url: String,
    quality: String,
    /// The link answered with audio bytes (or was not checked).
    checked: bool,
    /// 后台正在验真实档位：前端据此先显示跳动的点，探到了再换。
    verifying: bool,
}

pub struct Service {
    pub data_dir: PathBuf,
    pub store: Store,
    pub userapis: UserApis,
    audio: Arc<AudioCache>,
    /// Loopback HTTP port for `<audio>` on WKWebView (custom schemes are MEDIA_ERR_SRC_NOT_SUPPORTED).
    audio_port: Mutex<Option<u16>>,
    lyric_cache: Mutex<HashMap<String, lx_core::LyricInfo>>,
    downloads: Arc<download::Downloads>,
    /// Weak self, so a spawned download task can call music_url.
    me: std::sync::OnceLock<std::sync::Weak<Service>>,
    /// 后台验出来的真实档位（song id → quality）。播放不等它，前端随后自己来问。
    probed: Mutex<HashMap<String, String>>,
    /// 详情接口补到的元数据（song id → meta）：同一首歌下多档只请求一次。
    meta_cache: Mutex<HashMap<String, lx_core::MusicMeta>>,
    /// 同时最多 4 个验真任务：快速连续切歌时别把带宽全占了。
    probes: Arc<tokio::sync::Semaphore>,
}

/// Awaits the same async function on whichever platform crate `$src` names.
macro_rules! on_source {
    ($src:expr, $f:ident ( $($arg:expr),* )) => {
        match $src {
            "kw" => lx_kw::$f($($arg),*).await,
            "kg" => lx_kg::$f($($arg),*).await,
            "tx" => lx_tx::$f($($arg),*).await,
            "wy" => lx_wy::$f($($arg),*).await,
            "mg" => lx_mg::$f($($arg),*).await,
            other => bail!("unknown source: {other}"),
        }
    };
}

/// Same for the plain (non-async) functions.
macro_rules! on_source_sync {
    ($src:expr, $f:ident ( $($arg:expr),* )) => {
        match $src {
            "kw" => lx_kw::$f($($arg),*),
            "kg" => lx_kg::$f($($arg),*),
            "tx" => lx_tx::$f($($arg),*),
            "wy" => lx_wy::$f($($arg),*),
            "mg" => lx_mg::$f($($arg),*),
            other => bail!("unknown source: {other}"),
        }
    };
}

fn arg<T: for<'de> Deserialize<'de>>(args: &Value, key: &str) -> Result<T> {
    let v = args.get(key).cloned().unwrap_or(Value::Null);
    serde_json::from_value(v).map_err(|e| anyhow!("argument `{key}`: {e}"))
}

fn arg_or<T: for<'de> Deserialize<'de>>(args: &Value, key: &str, default: T) -> T {
    args.get(key).cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or(default)
}

fn to_json<T: serde::Serialize>(v: T) -> Result<Value> {
    Ok(serde_json::to_value(v)?)
}

impl Service {
    pub fn new(data_dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&data_dir)?;
        let store = Store::new(data_dir.join("store"))?;
        let downloads = download::Downloads::new(
            data_dir.join("download"),
            download::default_music_dir(),
            download::DEFAULT_CONCURRENCY,
        )?;
        // Restore the folder the listener picked last time.
        if let Ok(v) = store.get("download") {
            Self::apply_download_config(&downloads, &v);
        }
        Ok(Self {
            store,
            userapis: UserApis::new(data_dir.join("userapi"))?,
            audio: Arc::new(AudioCache::new(data_dir.join("cache").join("audio"))?),
            downloads: Arc::new(downloads),
            me: std::sync::OnceLock::new(),
            probed: Mutex::new(HashMap::new()),
            probes: Arc::new(tokio::sync::Semaphore::new(4)),
            audio_port: Mutex::new(None),
            data_dir,
            lyric_cache: Mutex::new(HashMap::new()),
            meta_cache: Mutex::new(HashMap::new()),
        })
    }

    /// Lets download tasks reach `music_url`; call once after wrapping in `Arc`.
    pub fn init_self(self: &Arc<Self>) {
        let _ = self.me.set(Arc::downgrade(self));
    }

    /// 把 store「download」键重放到 Downloads 状态（new 与导入共用）。
    fn apply_download_config(downloads: &download::Downloads, v: &Value) {
        if let Some(p) = v.get("pace").and_then(|x| x.as_str()) {
            downloads.set_pace(download::Pace::parse(p));
        }
        if let Some(d) = v.get("dir").and_then(|x| x.as_str()) {
            if !d.trim().is_empty() {
                let _ = downloads.set_dir(PathBuf::from(d));
            }
        }
        if let Some(n) = v.get("parallel").and_then(|x| x.as_u64()) {
            downloads.set_concurrency(n as usize);
        }
        if let Some(f) = v.get("fileName").and_then(|x| x.as_str()) {
            downloads.set_file_name_template(download::FileNameTemplate::parse(f));
        }
        if let Some(b) = v.get("skipExisting").and_then(|x| x.as_bool()) {
            downloads.set_skip_existing(b);
        }
    }

    /// 用户数据 → 备份 JSON。
    ///
    /// `keys = Some([...])` 时只导出这些 store 键（分项导出：设置 / 歌单 …）；
    /// 传 `None` 保持老行为（全量）。`with_sources = false` 时不带音源脚本。
    pub fn export_payload(&self, keys: Option<&[String]>, with_sources: bool) -> Result<Value> {
        let mut store = serde_json::Map::new();
        for key in self.store.keys()? {
            if let Some(ks) = keys {
                if !ks.iter().any(|k| k == &key) {
                    continue;
                }
            }
            if let Ok(v) = self.store.get(&key) {
                if !v.is_null() {
                    store.insert(key, v);
                }
            }
        }
        let sources = if with_sources { self.userapis.export_all()? } else { Vec::new() };
        Ok(json!({
            "app": "lx-am",
            "schema": 1,
            "exportedAt": lx_core::util::now_ms(),
            "store": Value::Object(store),
            "sources": sources,
        }))
    }

    /// 导入备份：写回 store 键、去重导入音源并重启运行时、重放下载设置。
    /// 返回摘要（键数 / 新导入的源数）。
    /// `keys = Some([...])` 只写回这些键（其余键一律不动，分项导入不会覆盖别的设置）；
    /// `with_sources = false` 时跳过音源脚本。
    pub async fn import_payload(&self, payload: &Value, keys: Option<&[String]>, with_sources: bool) -> Result<Value> {
        if payload.get("app").and_then(|v| v.as_str()) != Some("lx-am") {
            bail!("不是 lx-am 的备份文件");
        }
        let empty_map = serde_json::Map::new();
        let store_obj = payload.get("store").and_then(|v| v.as_object()).unwrap_or(&empty_map);
        let mut n_keys = 0usize;
        for (k, v) in store_obj {
            if let Some(ks) = keys {
                if !ks.iter().any(|x| x == k) {
                    continue;
                }
            }
            self.store.set(k, v)?;
            n_keys += 1;
        }
        let sources: Vec<userapi::UserApiInfo> = if with_sources {
            payload
                .get("sources")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let n_sources = self.userapis.import_all(&sources)?;
        if let Ok(v) = self.store.get("download") {
            Self::apply_download_config(&self.downloads, &v);
        }
        // 音源运行时重启放后台：脚本 init 可能做网络请求（真机实录：卡住导入几十秒无响应），
        // 摘要先返回给 UI，源加载完自动可用。
        if let Some(me) = self.me.get().and_then(|w| w.upgrade()) {
            tokio::spawn(async move {
                me.userapis.restore().await;
                eprintln!("import: 源运行时已按导入清单重启");
            });
        } else {
            self.userapis.restore().await;
        }
        Ok(json!({ "storeKeys": n_keys, "sources": n_sources }))
    }

    /// 播放缓存的只读句柄：轻量模式的 Rust 播放器直接拿缓存文件喂解码器。
    pub fn audio_cache(&self) -> &Arc<AudioCache> {
        &self.audio
    }

    fn me_arc(&self) -> Option<Arc<Service>> {
        self.me.get().and_then(|w| w.upgrade())
    }

    /// Starts the preferred custom source, then warms the rest as a fallback pool.
    pub async fn restore(&self) {
        self.userapis.restore().await;
    }

    /// Serve cached audio on `127.0.0.1:<ephemeral>` so WKWebView's AVPlayer can play it.
    pub fn start_audio_loopback(self: &Arc<Self>) -> Result<u16> {
        if let Some(p) = *self.audio_port.lock().unwrap() {
            return Ok(p);
        }
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("audio http bind: {e}"))?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or_else(|| anyhow!("audio http: expected a TCP address"))?;
        *self.audio_port.lock().unwrap() = Some(port);
        let svc = Arc::clone(self);
        std::thread::Builder::new()
            .name("lx-audio-http".into())
            .spawn(move || audio_loopback_thread(svc, server))
            .map_err(|e| anyhow!("audio http thread: {e}"))?;
        Ok(port)
    }

    pub async fn call(&self, cmd: &str, args: Value) -> Result<Value> {
        let src = || arg::<String>(&args, "source");
        match cmd {
            "sources" => Ok(json!(SOURCES)),
            "search" => {
                let s = src()?;
                let kw: String = arg(&args, "keyword")?;
                let page = arg_or(&args, "page", 1u32).max(1);
                let limit = arg_or(&args, "limit", 30u32).clamp(1, 100);
                to_json(on_source!(s.as_str(), search(&kw, page, limit))?)
            }
            // Catalogue search (artists / albums / playlists). `source: "all"`
            // fans out to every platform that has one and merges in SOURCES
            // order; a platform that fails (or has none, e.g. Migu) just
            // contributes nothing.
            "catalogSearch" => {
                let s = src()?;
                let kw: String = arg(&args, "keyword")?;
                let kind: String = arg(&args, "kind")?;
                let page = arg_or(&args, "page", 1u32).max(1);
                let limit = arg_or(&args, "limit", 30u32).clamp(1, 100);
                if s == "all" {
                    // 每个平台一个 future。`on_source!` 在宏内部就 await，
                    // 拿不到 future，所以这里按名字手写分发。
                    let mut futs = Vec::new();
                    for name in ["kw", "kg", "tx", "wy"] {
                        let (kw2, kind2) = (kw.clone(), kind.clone());
                        futs.push(async move {
                            match name {
                                "kw" => lx_kw::search_catalog(&kw2, &kind2, page, limit).await,
                                "kg" => lx_kg::search_catalog(&kw2, &kind2, page, limit).await,
                                "tx" => lx_tx::search_catalog(&kw2, &kind2, page, limit).await,
                                "wy" => lx_wy::search_catalog(&kw2, &kind2, page, limit).await,
                                _ => Ok(lx_core::CatalogResult::default()),
                            }
                        });
                    }
                    let mut list = Vec::new();
                    let mut total = 0u64;
                    let mut all_page = 1u32;
                    for res in futures::future::join_all(futs).await {
                        if let Ok(r) = res {
                            total += r.total;
                            all_page = all_page.max(r.all_page);
                            list.extend(r.list);
                        }
                    }
                    to_json(lx_core::CatalogResult { list, total, all_page })
                } else {
                    to_json(on_source!(s.as_str(), search_catalog(&kw, &kind, page, limit))?)
                }
            }
            "tipSearch" => {
                let s = src()?;
                let kw: String = arg(&args, "keyword")?;
                to_json(on_source!(s.as_str(), tip_search(&kw))?)
            }
            "hotSearch" => {
                let s = src()?;
                to_json(on_source!(s.as_str(), hot_search())?)
            }
            "lyric" => {
                let info: MusicInfo = arg(&args, "info")?;
                if let Some(l) = self.lyric_cache.lock().unwrap().get(&info.id) {
                    return to_json(l);
                }
                let l = on_source!(info.source.as_str(), lyric(&info))?;
                let mut c = self.lyric_cache.lock().unwrap();
                if c.len() > 300 {
                    c.clear();
                }
                c.insert(info.id.clone(), l.clone());
                to_json(l)
            }
            "pic" => {
                let info: MusicInfo = arg(&args, "info")?;
                to_json(on_source!(info.source.as_str(), pic(&info))?)
            }
            "resizePic" => {
                let s = src()?;
                let url: String = arg(&args, "url")?;
                let px = arg_or(&args, "px", 600u32);
                Ok(json!(on_source_sync!(s.as_str(), resize_pic(&url, px))))
            }
            "leaderboards" => {
                let s = src()?;
                to_json(on_source!(s.as_str(), leaderboards())?)
            }
            "leaderboardList" => {
                let s = src()?;
                let bangid: String = arg(&args, "bangid")?;
                let page = arg_or(&args, "page", 1u32).max(1);
                to_json(on_source!(s.as_str(), leaderboard_list(&bangid, page))?)
            }
            "songlistSorts" => {
                let s = src()?;
                to_json(on_source_sync!(s.as_str(), songlist_sorts()))
            }
            "songlistTags" => {
                let s = src()?;
                to_json(on_source!(s.as_str(), songlist_tags())?)
            }
            "songlistList" => {
                let s = src()?;
                let sort: String = arg_or(&args, "sortId", String::new());
                let tag: String = arg_or(&args, "tagId", String::new());
                let page = arg_or(&args, "page", 1u32).max(1);
                to_json(on_source!(s.as_str(), songlist_list(&sort, &tag, page))?)
            }
            "songlistDetail" => {
                let s = src()?;
                let id: String = arg(&args, "id")?;
                let page = arg_or(&args, "page", 1u32).max(1);
                to_json(on_source!(s.as_str(), songlist_detail(&id, page))?)
            }
            "catalogDetail" => {
                let s = src()?;
                let id: String = arg(&args, "id")?;
                let kind: String = arg(&args, "kind")?;
                let page = arg_or(&args, "page", 1u32).max(1);
                match kind.as_str() {
                    "album" => to_json(on_source!(s.as_str(), album_detail(&id, page))?),
                    "artist" => to_json(on_source!(s.as_str(), artist_detail(&id, page))?),
                    other => bail!("catalogDetail: unknown kind `{other}`"),
                }
            }
            "musicUrl" => {
                let info: MusicInfo = arg(&args, "info")?;
                let quality: String = arg_or(&args, "quality", "320k".to_string());
                self.music_url(&info, &quality).await
            }
            "qualityProbe" => {
                let song_id: String = arg(&args, "songId")?;
                let hit = self.probed.lock().unwrap().get(&song_id).cloned();
                Ok(hit.map(Value::String).unwrap_or(Value::Null))
            }
            "userApiList" => to_json(self.userapis.list()),
            "userApiStatus" => to_json(self.userapis.status()),
            "userApiImport" => {
                let script: String = arg(&args, "script")?;
                to_json(self.userapis.import(&script).await?)
            }
            "userApiImportUrl" => {
                let url: String = arg(&args, "url")?;
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    bail!("只支持 http(s) 链接");
                }
                let script = lx_core::http::get_text(&url, &[]).await?;
                to_json(self.userapis.import(&script).await?)
            }
            "userApiRemove" => {
                let id: String = arg(&args, "id")?;
                self.userapis.remove(&id).await?;
                to_json(self.userapis.list())
            }
            "userApiActivate" => {
                let id: Option<String> = arg_or(&args, "id", None);
                self.userapis.activate(id.as_deref()).await;
                to_json(self.userapis.status())
            }
            "userApiSetEnabled" => {
                let id: String = arg(&args, "id")?;
                let enabled: bool = arg(&args, "enabled")?;
                self.userapis.set_enabled(&id, enabled).await?;
                to_json(self.userapis.status())
            }
            "audioCached" => {
                let song_id: String = arg(&args, "songId")?;
                let quality: String = arg_or(&args, "quality", "320k".to_string());
                // exact = 手动选档（requalify）：只认这一档自己的缓存
                let exact: bool = arg_or(&args, "exact", false);
                match self.audio.lookup(&song_id, &quality, exact) {
                    Some(h) => to_json(h),
                    None => Ok(Value::Null),
                }
            }
            "audioCacheSave" => {
                let song_id: String = arg(&args, "songId")?;
                let quality: String = arg_or(&args, "quality", "320k".to_string());
                let url: String = arg(&args, "url")?;
                let via: Option<String> = arg_or(&args, "via", None);
                self.audio.save(&song_id, &quality, &url, via).await?;
                // 刚存进去的就是这一档，精确查
                match self.audio.lookup(&song_id, &quality, true) {
                    Some(h) => to_json(h),
                    None => Ok(Value::Null),
                }
            }
            "audioCacheDrop" => {
                let key: String = arg(&args, "key")?;
                self.audio.drop_key(&key);
                Ok(Value::Bool(true))
            }
            "audioCacheInfo" => {
                let (bytes, count) = self.audio.info();
                Ok(json!({
                    "bytes": bytes,
                    "count": count,
                    "label": lx_core::util::size_format(bytes),
                    "limitBytes": self.audio.limit(),
                    "limitLabel": lx_core::util::size_format(self.audio.limit()),
                }))
            }
            // 缓存上限（MB）：设置页滑杆推过来，超出的最久没听的当场删掉
            "audioCacheLimit" => {
                let mb: u64 = arg(&args, "mb")?;
                self.audio.set_limit(mb.saturating_mul(1024 * 1024));
                let (bytes, _) = self.audio.info();
                Ok(json!({ "limitBytes": self.audio.limit(), "bytes": bytes }))
            }
            "audioCacheClear" => {
                self.audio.clear();
                Ok(Value::Bool(true))
            }
            "audioLocalBase" => match *self.audio_port.lock().unwrap() {
                Some(p) => Ok(Value::String(format!("http://127.0.0.1:{p}"))),
                None => Ok(Value::Null),
            },
            "audioQuality" => {
                // 本地文件：读文件头判断真实编码/码率，胶囊和下载列表都靠它
                let path: String = arg(&args, "path")?;
                Ok(match tag::detect_quality(std::path::Path::new(&path)) {
                    Some(q) => Value::String(q),
                    None => Value::Null,
                })
            }
            "downloadAdd" => {
                let songs: Vec<MusicInfo> = arg(&args, "songs")?;
                let quality: String = arg_or(&args, "quality", "320k".to_string());
                if songs.is_empty() {
                    bail!("没有选中歌曲");
                }
                let ids = self.downloads.enqueue(&songs, &quality);
                match self.me_arc() {
                    Some(me) => {
                        for (i, id) in ids.iter().enumerate() {
                            Service::spawn_job(Arc::clone(&me), id.clone(), songs[i].clone(), quality.clone());
                        }
                    }
                    None => bail!("下载器还没就绪"),
                }
                Ok(json!({ "ids": ids, "queued": ids.len() }))
            }
            "downloadList" => {
                let (bytes, done, active) = self.downloads.stats();
                let dir = self.downloads.dir();
                Ok(json!({
                    "jobs": self.downloads.list(),
                    "dir": dir.to_string_lossy(),
                    "bytes": bytes,
                    "done": done,
                    "active": active,
                    "pace": self.downloads.pace().key(),
                    "paused": self.downloads.is_paused(),
                }))
            }
            "downloadRetry" => {
                let id: String = arg(&args, "id")?;
                let job = self.downloads.get(&id).ok_or_else(|| anyhow!("任务不存在"))?;
                if matches!(job.state, download::State::Running | download::State::Pending) {
                    bail!("这个任务还在下载中");
                }
                let song = job.song.clone().ok_or_else(|| anyhow!("缺少歌曲信息，无法重试"))?;
                self.downloads.reset(&id);
                if let Some(me) = self.me_arc() {
                    Service::spawn_job(me, id.clone(), song, job.quality.clone());
                }
                Ok(json!({ "ok": true }))
            }
            "downloadPause" => {
                let paused: bool = arg_or(&args, "paused", true);
                let was_paused = self.downloads.is_paused();
                self.downloads.set_paused(paused);
                // 不用补拉起：排队中的任务一直活着，只是在 permit 里占着名额等标志解除，
                // 这里一放开它们自己就接着开工（以前任务会主动退出，才需要在这里重新 spawn）
                let _ = was_paused;
                Ok(json!({ "paused": paused }))
            }
            "downloadRemove" => {
                let id: String = arg(&args, "id")?;
                Ok(json!({ "ok": self.downloads.remove(&id) }))
            }
            "downloadClear" => Ok(json!({ "removed": self.downloads.clear_finished() })),
            "localDirs" => {
                let music = local::music_dir();
                let dl = self.downloads.dir();
                Ok(json!({
                    "music": music.to_string_lossy(),
                    "musicExists": music.is_dir(),
                    "download": dl.to_string_lossy(),
                    "downloadExists": dl.is_dir(),
                }))
            }
            "localScan" => {
                let dirs: Vec<String> = arg_or(&args, "dirs", Vec::new());
                if dirs.is_empty() {
                    bail!("还没有选择文件夹");
                }
                Ok(local::scan(&dirs))
            }
            "localPic" => {
                let path: String = arg(&args, "path")?;
                to_json(local::pic_data_url(&path)?)
            }
            "localLyric" => {
                let path: String = arg(&args, "path")?;
                to_json(local::lyric_text(&path)?)
            }
            "downloadOpenDir" => {
                let dir = self.downloads.dir();
                std::fs::create_dir_all(&dir)?;
                open_folder(&dir)?;
                Ok(Value::Bool(true))
            }
            "downloadSettings" => {
                let want_read = args.get("dir").is_none()
                    && args.get("pace").is_none()
                    && args.get("parallel").is_none()
                    && args.get("fileName").is_none()
                    && args.get("skipExisting").is_none();
                if want_read {
                    return Ok(json!({
                        "dir": self.downloads.dir().to_string_lossy(),
                        "pace": self.downloads.pace().key(),
                        "concurrency": download::DEFAULT_CONCURRENCY,
                        "parallel": self.downloads.concurrency(),
                        "fileName": self.downloads.file_name_template().key(),
                        "skipExisting": self.downloads.skip_existing(),
                    }));
                }
                if let Some(d) = args.get("dir").and_then(|v| v.as_str()) {
                    let d = d.trim();
                    if d.is_empty() {
                        bail!("下载目录不能为空");
                    }
                    self.downloads.set_dir(PathBuf::from(d))?;
                }
                let mut cur = self.store.get("download").unwrap_or(Value::Null);
                if !cur.is_object() {
                    cur = json!({});
                }
                if let Some(p) = args.get("pace").and_then(|v| v.as_str()) {
                    let pace = download::Pace::parse(p);
                    self.downloads.set_pace(pace);
                    cur["pace"] = json!(pace.key());
                }
                if let Some(n) = args.get("parallel").and_then(|v| v.as_u64()) {
                    self.downloads.set_concurrency(n as usize);
                    cur["parallel"] = json!(self.downloads.concurrency());
                }
                if let Some(f) = args.get("fileName").and_then(|v| v.as_str()) {
                    let t = download::FileNameTemplate::parse(f);
                    self.downloads.set_file_name_template(t);
                    cur["fileName"] = json!(t.key());
                }
                if let Some(b) = args.get("skipExisting").and_then(|v| v.as_bool()) {
                    self.downloads.set_skip_existing(b);
                    cur["skipExisting"] = json!(b);
                }
                cur["dir"] = json!(self.downloads.dir().to_string_lossy());
                self.store.set("download", &cur)?;
                Ok(json!({
                    "dir": self.downloads.dir().to_string_lossy(),
                    "pace": self.downloads.pace().key(),
                    "parallel": self.downloads.concurrency(),
                    "fileName": self.downloads.file_name_template().key(),
                    "skipExisting": self.downloads.skip_existing(),
                }))
            }
            "storeGet" => {
                let key: String = arg(&args, "key")?;
                self.store.get(&key)
            }
            "storeSet" => {
                let key: String = arg(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                self.store.set(&key, &value)?;
                Ok(Value::Bool(true))
            }
            other => bail!("unknown command: {other}"),
        }
    }

    /// Asks the preferred custom source first (as before: up to two qualities,
    /// 30 s each), then all other loaded sources at once; the first good link wins.
    ///
    /// When there is another source to turn to, a link is checked with a 16-byte
    /// ranged GET, so a script that hands back a dead link (HTTP error, an HTML
    /// page, a relay that never answers) is skipped. Only the preferred source's
    /// link is used unchecked, as a last resort: that is what playback did before
    /// there were fallbacks, and `<audio>` may play what the check could not.
    /// The audio streams straight into `<audio>`; a copy goes into the cache in
    /// the background, so nothing waits on a full download.
    pub async fn music_url(&self, info: &MusicInfo, want: &str) -> Result<Value> {
        self.music_url_ext(info, want, false).await
    }

    /// strict = 逐档验真（下载用）：脚本声称给了这一档、实测却是更低一档，就当这一档没取到，
    /// 继续往下试，直到有一档名副其实。播放用 false：第一个能播的就用，只是把档位标真。
    pub async fn music_url_ext(&self, info: &MusicInfo, want: &str, strict: bool) -> Result<Value> {
        let ids = self.userapis.ranked_ids(&info.source);
        let Some((first, rest)) = ids.split_first() else {
            if self.userapis.loaded() == 0 {
                bail!("还没有启用中的自定义源。到「设置 → 自定义源」导入并启用一个洛雪音乐自定义源脚本后再播放。");
            }
            bail!("已导入的自定义源都不支持这个平台");
        };
        let check = !rest.is_empty();
        let (spare, primary_err) = match self.pick_from(first, info, want, PRIMARY_TIMEOUT, check, strict).await {
            Ok(p) if p.checked => return Ok(self.picked(first, info, p)),
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };

        let mut racing: futures::stream::FuturesUnordered<_> = rest
            .iter()
            .map(|id| async move {
                let r = tokio::time::timeout(FALLBACK_BUDGET, self.pick_from(id, info, want, FALLBACK_BUDGET, true, strict))
                    .await
                    .unwrap_or_else(|_| Err(anyhow!("自定义源请求超时")));
                (id, r)
            })
            .collect();
        let mut failed = 0;
        while let Some((id, r)) = futures::StreamExt::next(&mut racing).await {
            match r {
                Ok(p) if p.checked => {
                    self.userapis.note(&format!("首选源没拿到可用链接，已改用「{}」", self.userapis.name_of(id)));
                    return Ok(self.picked(id, info, p));
                }
                Ok(_) | Err(_) => failed += 1,
            }
        }
        if let Some(p) = spare {
            return Ok(self.picked(first, info, p));
        }
        let e = primary_err.unwrap_or_else(|| anyhow!("所有自定义源都没拿到播放链接"));
        if failed > 0 {
            bail!("{e}（另外 {failed} 个自定义源也没拿到）");
        }
        Err(e)
    }

    /// Asks one source, walking down at most two qualities.
    async fn pick_from(&self, id: &str, info: &MusicInfo, want: &str, timeout: Duration, check: bool, strict: bool) -> Result<Pick> {
        // 每次重新取链先丢掉上一次的验真结论，别让旧结果套到新链接上
        self.probed.lock().unwrap().remove(&info.id);
        let rt = self.userapis.runtime_of(id).ok_or_else(|| anyhow!("自定义源未就绪"))?;
        let qs = if strict { userapi::qualities_down(&rt, info, want) } else { userapi::qualities_for(&rt, info, want) };
        // 取链决策写进「自定义源 → 日志」，出问题时能直接看到要的档位、脚本声明和候选顺序，
        // 不用猜（「设置了母带却只拿到 Hi-Res」这类问题全靠这一行定位）。
        let caps = rt.init.sources.get(&info.source).map(|c| c.qualitys.join("/")).unwrap_or_default();
        self.userapis.note(&format!(
            "[取链] 《{}》({}) 要 {} → 候选 {}{}（源：{}）",
            info.name,
            info.source,
            want,
            if qs.is_empty() { "空".to_string() } else { qs.join(" > ") },
            if caps.is_empty() { "，脚本没声明该平台音质".to_string() } else { format!("，脚本声明 {caps}") },
            rt.meta.name
        ));
        if qs.is_empty() {
            self.userapis.record(id, false);
            bail!("自定义源「{}」没有这首歌可用的音质", rt.meta.name);
        }
        let mut last_err = None;
        let mut spare = None;
        // 严格模式下「能播但档位不对」的候选：都不名副其实时就是它（按实测档位标）
        let mut degraded: Option<Pick> = None;
        for q in qs {
            match rt.music_url_timed(info, &q, timeout).await {
                Ok(url) => {
                    // 无损以上那几档也要探一次体积：脚本常见「说是给 Hi-Res、其实拿 flac
                    // 顶上」，不量一下就会把 flac 当 Hi-Res 播、还一直显示 Hi-Res。
                    // 播放要快：元数据里这一档有体积就直接信（零探测）；没体积、又属于无损
                    // 以上，或者链接一看就是 .ogg，才花一次 16 字节探测。下载（strict）一律验。
                    // 「可达性」和「档位真不真」是两件事，别搅在一起：
                    //  - check：多源时确认首选源给的链接真能播，探不到就往备用源退；
                    //  - verify：要不要量一下这一档到底是不是名副其实。
                    // 播放路径 check=false 时不能因为探测失败就判「链接打不开」，
                    // 那会把一条能播的链接扔掉（以前 measure 合一的时候就这么错过）。
                    //
                    // 无损族（母带 / Hi-Res / 无损…）一律要验：脚本最爱干的活就是
                    // 「要母带给你一个 flac」，而防守只有读文件头才能看出来。
                    let lossless_ask = is_lossless(&q);
                    let verify = strict || lossless_ask || looks_downgradable(info, &q) || audiocache::url_is_ogg(&url);

                    let mut bytes = 0u64;
                    let checked = if !check {
                        true
                    } else {
                        match audiocache::probe_len(&url).await {
                            Ok(n) => {
                                bytes = n;
                                true
                            }
                            Err(_) => false,
                        }
                    };
                    if checked {
                        let real = if !verify {
                            q.clone()
                        } else if strict {
                            // 下载：同步量，体积 + 文件头都要（下载慢一点无所谓，档位必须真）
                            let b = if bytes > 0 { bytes } else { audiocache::probe_len(&url).await.unwrap_or(0) };
                            settle_quality(info, &q, &url, b).await
                        } else {
                            // 播放不等探测：先把请求档报上去让声音出来，后台验完写进表，
                            // 前端随后查一次把徽标改成真实档位（起播零等待）。
                            if let Some(me) = self.me_arc() {
                                let sem = Arc::clone(&me.probes);
                                let (i2, u2, q2) = (info.clone(), url.clone(), q.clone());
                                tokio::spawn(async move {
                                    let _permit = sem.acquire().await.ok();
                                    // 10 秒还没探出来就放弃，徽标按声明档显示就好
                                    let bytes = tokio::time::timeout(
                                        Duration::from_secs(10),
                                        audiocache::probe_len(&u2),
                                    )
                                    .await
                                    .ok()
                                    .and_then(|r| r.ok())
                                    .unwrap_or(0);
                                    // 体积只能分大档，母带 / Hi-Res / 无损得读文件头才分得清
                                    let real = settle_quality(&i2, &q2, &u2, bytes).await;
                                    // 不管和声明一不一样都记下来：前端要知道「验完了」才能停，
                                    // 否则它得空转到 10 秒超时。
                                    me.probed.lock().unwrap().insert(i2.id.clone(), real);
                                });
                            }
                            q.clone()
                        };
                        let verifying = !strict && verify && real == q;
                        if real != q {
                            self.userapis.note(&format!(
                                "[取链] {} 实际给的是 {}（实测 {} 字节），按真实档位记",
                                q, real, bytes
                            ));
                        }
                        // 只有「实测比要的更低」才算没取到；脚本给得更高（要 Hi-Res 却给了
                        // 母带）是赚了，直接用，别把它当失败往下掉。
                        let rank = |x: &str| userapi::QUALITY_ORDER.iter().position(|y| *y == x).unwrap_or(99);
                        if strict && real != q && rank(&real) > rank(&q) {
                            // 下载场景：脚本说给了这一档，实测不是 —— 当成这一档没取到，继续往下
                            self.userapis.note(&format!("[取链] {} 实际是 {}，下载要真档位，继续往下试", q, real));
                            last_err = Some(anyhow!("自定义源「{}」把 {} 当 {} 给", rt.meta.name, real, q));
                            degraded = Some(Pick { url, quality: real.clone(), checked: true, verifying: false });
                            continue;
                        }
                        self.userapis.note(&format!("[取链] {} 拿到链接（{}）", q, short_url(&url)));
                        self.userapis.record(id, true);
                        return Ok(Pick { url, quality: real, checked: true, verifying });
                    }
                    self.userapis.note(&format!("[取链] {} 给的链接打不开，往下退", q));
                    last_err = Some(anyhow!("自定义源「{}」给的链接打不开", rt.meta.name));
                    spare.get_or_insert(Pick { url, quality: q, checked: false, verifying: false });
                }
                Err(e) => {
                    let hung = e.to_string().contains("超时");
                    self.userapis.note(&format!("[取链] {} 失败：{e}", q));
                    last_err = Some(e);
                    // A hung script will not answer a lower quality any faster.
                    if hung {
                        break;
                    }
                }
            }
        }
        self.userapis.record(id, false);
        // 优先给「能播且档位是真话」的那个；其次才是链接打不开的兜底
        match degraded.or(spare) {
            Some(p) => Ok(p),
            None => Err(last_err.unwrap_or_else(|| anyhow!("自定义源「{}」没拿到播放链接", rt.meta.name))),
        }
    }

    /// The reply for the UI, and a background copy into the audio cache.
    fn picked(&self, id: &str, info: &MusicInfo, p: Pick) -> Value {
        let via = self.userapis.name_of(id);
        let fallback = self.userapis.active_id().as_deref() != Some(id);
        let cache = Arc::clone(&self.audio);
        let (song, quality, url, name) = (info.id.clone(), p.quality.clone(), p.url.clone(), via.clone());
        tokio::spawn(async move {
            // Let the player get its first bytes before a second download competes.
            tokio::time::sleep(Duration::from_secs(8)).await;
            let _ = cache.save(&song, &quality, &url, Some(name)).await;
        });
        json!({ "url": p.url, "quality": p.quality, "via": via, "fallback": fallback, "verifying": p.verifying })
    }

    /// Serves a cached audio file (Range requests supported so the player can seek).
    pub async fn audio_http(&self, key: &str, range: Option<&str>, head: bool) -> Result<AudioBody> {
        self.audio.serve(key, range, head).await
    }

    /// Serves a local audio file (the `lxfile` scheme), with byte ranges so the
    /// player can seek inside long FLACs without reading them whole.
    pub async fn file_http(&self, path: &str, range: Option<&str>, head: bool) -> Result<AudioBody> {
        local::file_http(path, range, head).await
    }

    /// Rewrites a cover URL to about `px` when its platform's CDN can size it.
    pub fn sized_pic(source: &str, url: &str, px: u32) -> String {
        match source {
            "kw" => lx_kw::resize_pic(url, px),
            "kg" => lx_kg::resize_pic(url, px),
            "tx" => lx_tx::resize_pic(url, px),
            "wy" => lx_wy::resize_pic(url, px),
            "mg" => lx_mg::resize_pic(url, px),
            _ => url.to_string(),
        }
    }

    /// Fetches a cover through a small disk cache, optionally resized for its
    /// platform first. Returns (bytes, content type).
    pub async fn image_sized(&self, url: &str, source: Option<&str>, px: Option<u32>) -> Result<(Vec<u8>, String)> {
        let url = match (source, px) {
            (Some(s), Some(px)) => Self::sized_pic(s, url, px),
            _ => url.to_string(),
        };
        self.image(&url).await
    }

    /// Fetches a cover through a small disk cache. Returns (bytes, content type).
    pub async fn image(&self, url: &str) -> Result<(Vec<u8>, String)> {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            bail!("bad image url");
        }
        let dir = self.data_dir.join("cache").join("img");
        let path = dir.join(lx_core::util::md5_hex(url));
        let bytes = match tokio::fs::read(&path).await {
            Ok(b) if !b.is_empty() => b,
            _ => {
                let b = lx_core::http::get_bytes(url, &[]).await?;
                tokio::fs::create_dir_all(&dir).await.ok();
                tokio::fs::write(&path, &b).await.ok();
                b
            }
        };
        let ct = sniff_image(&bytes).to_string();
        Ok((bytes, ct))
    }
}

/// 无损以上：这几档最容易出现「脚本说给了这一档，其实拿更低一档顶上」。
fn is_lossless(q: &str) -> bool {
    matches!(q, "flac" | "flac24bit" | "hires" | "atmos" | "atmos_plus" | "master" | "wav" | "ape")
}

/// `size_format` 的反向：`"178.30MB"` / `"4.10MB"` → 字节。认不出就 0。
fn parse_size(s: &str) -> u64 {
    let t = s.trim();
    let num: String = t.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let unit: String = t[num.len()..].trim().to_uppercase();
    let n: f64 = num.parse().unwrap_or(0.0);
    let mul = match unit.trim_end_matches('B') {
        "K" => 1024.0,
        "M" => 1_048_576.0,
        "G" => 1_073_741_824.0,
        "T" => 1_099_511_627_776.0,
        _ => 1.0,
    };
    (n * mul) as u64
}

/// 定这一条链接到底是什么档位：体积能解释就信体积（只花一次 16 字节），
/// 解释不了就把开头 256 KB 拉下来读文件头 —— 只认文件本身，不信脚本的声称。
/// 把任意档位名吸附到界面上那 5 档：母带 / Hi-Res / 无损 / 高音质 / 标准
pub fn tier_of(q: &str) -> u8 {
    match q {
        "master" => 0,
        "atmos_plus" | "atmos" | "hires" | "flac24bit" => 1,
        "wav" | "ape" | "flac" => 2,
        "320k" => 3,
        _ => 4,
    }
}

pub async fn settle_quality(info: &MusicInfo, want: &str, url: &str, bytes: u64) -> String {
    let expected = info.meta._qualitys.get(want).and_then(|d| d.size.as_deref()).map(parse_size).unwrap_or(0);
    if expected > 0 && (bytes as f64) >= expected as f64 * 0.85 {
        return want.to_string();
    }
    match audiocache::sniff_url(url).await {
        Some(detected) => reconcile(want, &detected, info, bytes),
        None => matched_quality(info, want, bytes),
    }
}

/// 播放路径的轻量判定：不下载文件头，只看链接后缀和体积。
pub fn quick_quality(info: &MusicInfo, want: &str, url: &str, bytes: u64) -> String {
    if audiocache::url_is_ogg(url) {
        let secs = interval_secs(info.interval.as_deref().unwrap_or(""));
        if secs > 0 && bytes > 0 {
            let kbps = (bytes as f64 * 8.0 / secs as f64 / 1000.0).round() as u32;
            return audiocache::kbps_label(kbps);
        }
        return "ogg".to_string();
    }
    matched_quality(info, want, bytes)
}

/// 文件头判出来的真实档位 vs 脚本声称的档位，以文件为准。
///
/// 有损一律按实测报（请求 320k、给 128k 就报 128k）。两边都无损时只能看位深和
/// 采样率，母带和 Hi-Res 在文件头上是同一档（都是 24bit），这时候才回头信元数据
/// 里的体积：体积对得上就保留脚本那一档，对不上就老实报 Hi-Res。
pub fn reconcile(want: &str, detected: &str, info: &MusicInfo, bytes: u64) -> String {
    if detected == want {
        return want.to_string();
    }
    // OGG（Vorbis/Opus）都是有损：拿总字节和时长算平均码率报出去。
    // 有些平台点「母带/全景声」就回这么个 8 MB 的 ogg，以前会照脚本的话显示母带。
    if detected == "ogg" {
        let secs = interval_secs(info.interval.as_deref().unwrap_or(""));
        if secs > 0 && bytes > 0 {
            let kbps = (bytes as f64 * 8.0 / secs as f64 / 1000.0).round() as u32;
            return audiocache::kbps_label(kbps);
        }
        return "ogg".to_string();
    }
    if !is_lossless(detected) || !is_lossless(want) {
        return detected.to_string();
    }
    if detected == "flac24bit" {
        let exp = info.meta._qualitys.get(want).and_then(|d| d.size.as_deref()).map(parse_size).unwrap_or(0);
        if exp > 0 {
            if (bytes as f64) >= exp as f64 * 0.85 {
                return want.to_string();
            }
        } else if is_lossless(want) {
            // 元数据里这一档的体积是空的（QQ 常见：母带 / Hi-Res 两行都没大小），
            // 没有参照物就没法把「母带」和「Hi-Res」分开——平台母带本身就是 24bit flac，
            // 文件头上两者完全同形。这时候以脚本声明的档位为准，别把 178 MB 的真母带
            // 判成 Hi-Res，否则下载会一路降档，最后只落个 16bit 无损。
            return want.to_string();
        }
    }
    detected.to_string()
}

/// 这一档值不值得花一次探测去验：无损以上、而且元数据里连这一档的体积都没写。
/// 体积写全了（QQ 详情接口会给 `size_new`）就直接信它，别为每首歌多跑一次请求。
pub fn looks_downgradable(info: &MusicInfo, q: &str) -> bool {
    if !is_lossless(q) {
        return false;
    }
    // 整张表一个体积都没有（酷狗常见，它照样有母带）：没有参照物，探了也认不出档，
    // 白多一次请求，直接信脚本。
    let has_any_size = info
        .meta
        ._qualitys
        .values()
        .any(|d| d.size.as_deref().map(parse_size).unwrap_or(0) > 0);
    if !has_any_size {
        return false;
    }
    match info.meta._qualitys.get(q).and_then(|d| d.size.as_deref()) {
        Some(sz) => parse_size(sz) == 0,
        None => true,
    }
}

/// `"04:29"` / `"4:29"` / `"269"` → 秒。认不出返回 0。
pub fn interval_secs(v: &str) -> u64 {
    let t = v.trim();
    if t.is_empty() {
        return 0;
    }
    if let Ok(n) = t.parse::<u64>() {
        return n;
    }
    let mut secs = 0u64;
    for part in t.split(':') {
        let n: u64 = part.trim().parse().unwrap_or(0);
        secs = secs * 60 + n;
    }
    secs
}

/// 用实测体积校正档位标签。
///
/// 只在「明显小一截」时才改口（< 预期 75%）：跨平台兜底源给的同一档文件大小会有
/// 几个点出入，收得太紧会把好链接误判成降级。改口目标必须和实测体积对得上
/// （差 30% 以内），否则说明元数据本身不准，宁可保持原档位。
fn matched_quality(info: &MusicInfo, want: &str, bytes: u64) -> String {
    if bytes == 0 {
        return want.to_string();
    }
    let expected = info.meta._qualitys.get(want).and_then(|d| d.size.as_deref()).map(parse_size).unwrap_or(0);
    if expected > 0 && (bytes as f64) >= expected as f64 * 0.75 {
        return want.to_string();
    }
    // expected == 0：这一档连体积都没给，说明这首歌没有这一档的文件（界面里那一行
    // 也是空着没大小），那就干脆按实测体积认档，别硬撑成这一档。
    let mut best: Option<(u64, String)> = None;
    for (q, d) in &info.meta._qualitys {
        let Some(sz) = d.size.as_deref().map(parse_size).filter(|n| *n > 0) else { continue };
        let diff = sz.abs_diff(bytes);
        if best.as_ref().map(|(b, _)| diff < *b).unwrap_or(true) {
            best = Some((diff, q.clone()));
        }
    }
    match best {
        Some((diff, q)) if (diff as f64) <= bytes as f64 * 0.3 => q,
        _ => want.to_string(),
    }
}

/// 日志里只留能辨认的部分（域名 + 长度），不把带签名参数的整条地址写进去。
fn short_url(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    format!("{host}…（{} 字节）", url.len())
}

fn audio_loopback_thread(svc: Arc<Service>, server: tiny_http::Server) {
    let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
        Ok(rt) => rt,
        Err(_) => return,
    };
    let handle = rt.handle().clone();
    for req in server.incoming_requests() {
        let svc = svc.clone();
        let handle = handle.clone();
        std::thread::spawn(move || {
            let url = req.url().to_string();
            let mut resp = if *req.method() == tiny_http::Method::Options {
                tiny_http::Response::from_data(Vec::new()).with_status_code(204)
            } else if let Some(q) = url.strip_prefix("/audio?") {
                let key = q
                    .split('&')
                    .find_map(|kv| kv.split_once('=').filter(|(a, _)| *a == "k").map(|(_, v)| v.to_string()))
                    .and_then(|v| lx_core::urlencoding::decode(&v).ok().map(|s| s.into_owned()))
                    .unwrap_or_default();
                let range = req.headers().iter().find(|h| h.field.equiv("Range")).map(|h| h.value.as_str().to_string());
                let head = *req.method() == tiny_http::Method::Head;
                match handle.block_on(svc.audio_http(&key, range.as_deref(), head)) {
                    Ok(body) => {
                        let cl = if head { body.end.saturating_sub(body.start).saturating_add(1) } else { body.bytes.len() as u64 };
                        let mut r = tiny_http::Response::from_data(body.bytes)
                            .with_status_code(body.status)
                            .with_header(tiny_http::Header::from_bytes("Content-Type", body.mime.as_bytes()).unwrap())
                            .with_header(tiny_http::Header::from_bytes("Accept-Ranges", "bytes").unwrap())
                            .with_header(tiny_http::Header::from_bytes("Content-Length", cl.to_string().as_bytes()).unwrap());
                        if body.status == 206 {
                            let cr = format!("bytes {}-{}/{}", body.start, body.end, body.total);
                            r = r.with_header(tiny_http::Header::from_bytes("Content-Range", cr.as_bytes()).unwrap());
                        }
                        r
                    }
                    Err(_) => tiny_http::Response::from_string("not cached").with_status_code(404),
                }
            } else {
                tiny_http::Response::from_string("not found").with_status_code(404)
            };
            for (k, v) in [
                ("Access-Control-Allow-Origin", "*"),
                ("Access-Control-Allow-Headers", "range, content-type"),
                ("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS"),
                ("Access-Control-Expose-Headers", "content-type, content-length, content-range, accept-ranges"),
            ] {
                if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
                    resp.add_header(h);
                }
            }
            let _ = req.respond(resp);
        });
    }
}

fn sniff_image(b: &[u8]) -> &'static str {
    match b {
        [0xFF, 0xD8, ..] => "image/jpeg",
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Opens a folder in the system file manager. `explorer` wants the path as one
/// argv entry and returns a non-zero code even on success, so only spawn errors count.
fn open_folder(dir: &std::path::Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        c.arg(dir.as_os_str());
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(dir.as_os_str());
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(dir.as_os_str());
        c
    };
    cmd.spawn().map(drop).map_err(|e| anyhow!("无法打开文件夹：{e}"))
}

impl Service {
    /// Platform lyric, cache first. `None` when the platform has none.
    async fn lyric_info(&self, song: &MusicInfo) -> Option<lx_core::LyricInfo> {
        let cached = self.lyric_cache.lock().unwrap().get(&song.id).cloned();
        match cached {
            Some(l) => Some(l),
            None => self.fetch_lyric(song).await.ok(),
        }
    }

    async fn fetch_lyric(&self, song: &MusicInfo) -> Result<lx_core::LyricInfo> {
        on_source!(song.source.as_str(), lyric(song))
    }

    /// 下载封标签前把平台详情补进来：曲目号 / 碟号 / 发行日期 / 流派 / 唱片公司 /
    /// 语种 / BPM / 简介 / 作词作曲 / ReplayGain。
    ///
    /// 只走详情接口（wy `song/detail`、tx `get_song_detail_yqq`、kg `play/getdata`），
    /// 结果按 song id 缓存 —— 同一首歌下多档只多一次请求。失败就当没有，不影响下载。
    async fn meta_info(&self, song: &MusicInfo) -> Option<lx_core::MusicMeta> {
        if let Some(m) = self.meta_cache.lock().unwrap().get(&song.id).cloned() {
            return Some(m);
        }
        let got: Option<lx_core::MusicMeta> = match song.source.as_str() {
            "wy" => lx_wy::meta(song).await.ok().flatten(),
            "tx" => lx_tx::meta(song).await.ok().flatten(),
            // kg：`play/getdata` 现在带 SSA 风控（err_code 30020），匿名拿不到 authors，
            //     实现留在 `lx_kg::meta`，等接口放开再接回来。
            // kw / mg：网页接口本身没有这些字段。
            _ => None,
        };
        if let Some(m) = &got {
            self.meta_cache.lock().unwrap().insert(song.id.clone(), m.clone());
        }
        got
    }

    fn spawn_job(me: Arc<Service>, id: String, song: MusicInfo, quality: String) {
        tokio::spawn(async move {
            let _ = me.run_job(&id, &song, &quality).await;
        });
    }

    /// One download: resolve a link, pick a transport, write tags, move it home.
    ///
    /// Failures are recorded on the job rather than propagated: the download page
    /// is the place to look, and a dead link must not take the app down with it.
    async fn run_job(self: &Arc<Self>, id: &str, song: &MusicInfo, quality: &str) -> Result<()> {
        let dl = Arc::clone(&self.downloads);
        let canceled = dl.cancel_flag(id);
        let _permit = match dl.permit().await {
            Ok(Some(p)) => p,
            // 暂停中：退回排队（进度清零），恢复时由 downloadPause 重新拉起
            Ok(None) => {
                dl.reset(id);
                return Ok(());
            }
            Err(e) => {
                dl.fail(id, e.to_string());
                return Ok(());
            }
        };
        if dl.is_canceled(id) {
            return Ok(());
        }
        // Politeness gap: with a playlist queued, one request every few seconds is
        // what a person listening looks like, as opposed to a burst.
        let pace = dl.pace();
        let interval = song.interval.as_deref().map(download::parse_interval).unwrap_or(0);
        let gap = pace.gap(interval);
        if gap > Duration::from_millis(0) {
            tokio::time::sleep(gap).await;
            if dl.is_canceled(id) {
                return Ok(());
            }
        }
        dl.mark_running(id);

        // 起始档归一：老存档/老任务里可能还是 "best" 或空（0.3.17 之前的口径），
        // 一律当「母带」从最高档往下试，别让它掉进某个默认档。
        let want_q = match quality {
            "" | "best" => "master",
            q => q,
        };
        let got = match self.music_url_ext(song, want_q, true).await {
            Ok(v) => v,
            Err(e) => {
                dl.fail(id, format!("取不到下载链接：{e:#}"));
                return Ok(());
            }
        };
        let url = got.get("url").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        // 源回的实际音质（不是任务创建时那个「最高（自动）」），落库给下载列表显示
        let real_quality = got.get("quality").and_then(|v| v.as_str()).map(|s| s.to_string());
        if let Some(q) = real_quality.as_deref() {
            dl.note_quality(id, q);
        }
        if url.is_empty() {
            dl.fail(id, "源返回了空链接".into());
            return Ok(());
        }

        if download::is_playlist_url(&url) {
            dl.fail(id, "该音源只给流式播放列表（m3u8/mpd），这个版本不支持下载这类链接".into());
            return Ok(());
        }

        let dir = dl.dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            dl.fail(id, format!("无法创建下载目录：{e}"));
            return Ok(());
        }
        // Partial files live in a hidden subfolder so the music library never
        // shows a half-written track.
        let tmp_dir = dir.join(".xm-tmp");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let stem = download::file_stem(&song.name, &song.singer, dl.file_name_template());
        let id_owned = id.to_string();

        let fetched: Result<(std::path::PathBuf, String)> = {
            let part = tmp_dir.join(format!("{id}.part"));
            let prog = Arc::clone(&dl);
            let flag = Arc::clone(&canceled);
            let sid = id_owned.clone();
            let mime =
                download::fetch_to_part(&url, &part, &flag, pace.speed(), move |done, total| {
                    prog.progress(&sid, done, total)
                })
                .await?;
            let ext = download::ext_for_mime(&mime).to_string();
            let named = tmp_dir.join(format!("{id}.{ext}"));
            std::fs::rename(&part, &named).map_err(|e| anyhow!("无法重命名临时文件：{e}"))?;
            Ok((named, ext))
        };

        let (tmp, ext) = match fetched {
            Ok(v) => v,
            Err(e) => {
                // 暂停不是失败：任务退回排队，恢复后从头下（残件已删）
                if format!("{e:#}").contains(download::PAUSE_MSG) {
                    dl.reset(id);
                    return Ok(());
                }
                dl.fail(id, format!("{e:#}"));
                return Ok(());
            }
        };
        if dl.is_canceled(id) {
            let _ = std::fs::remove_file(&tmp);
            return Ok(());
        }

        // 「跳过已存在文件」只在「已在的那份和这次要的是同一档」时才跳过。
        // 同名不同音质（先下了无损、这次要母带）必须当成新版本另存成 (1)(2)，
        // 否则两个档位共用一个文件名，用户看到的就是「老版本被顶掉了、新档位没下到」。
        if dl.skip_existing() {
            let existing = dl.dir().join(format!("{stem}.{ext}"));
            if std::fs::metadata(&existing).map(|m| m.len() > 1024).unwrap_or(false) {
                let want = real_quality.as_deref().unwrap_or(quality);
                // 不合并档位后，「同一档」就是档位名完全相同：
                // hires 与 flac24bit、flac 与 wav 都算不同档，各自另存，不再互相顶掉。
                let same = crate::tag::detect_quality(&existing)
                    .map(|have| have == want)
                    .unwrap_or(true);
                if same {
                    dl.succeed(id, &existing, &ext, real_quality.clone());
                    return Ok(());
                }
                self.userapis.note(&format!(
                    "[下载] 已有同名文件但音质不同（已有 {}，这次要 {}），另存为新文件",
                    crate::tag::detect_quality(&existing).unwrap_or_else(|| "未知".into()),
                    want
                ));
            }
        }

        // Tags are best-effort: a file that plays without them still beats a
        // failed download. Pure-Rust lofty path. The lyric goes *inside* the
        // file only — no sidecar .lrc/.alrc beside the track.
        let linfo = self.lyric_info(song).await;
        {
            // 写标签前补一次详情元数据（曲目号/碟号/日期/流派/公司/BPM/语种/ReplayGain…），
            // 补不到的部分按原样留空；克隆一份再合并，不动下载任务里共享的 song。
            let mut tagged = song.clone();
            if let Some(extra) = self.meta_info(song).await {
                tagged.meta.fill_from(&extra);
            }
            // 优先把逐字版（洛雪 lxlyric → 增强 LRC）写进去，没有就退回普通 LRC
            let (lyric, alrc) = match linfo.as_ref() {
                Some(l) => {
                    let trans = l.tlyric.as_deref();
                    let roma = l.rlyric.as_deref();
                    (
                        Some(crate::tag::merge_extras(&l.lyric, trans, roma))
                            .filter(|s| !s.trim().is_empty()),
                        l.lxlyric
                            .as_deref()
                            .and_then(crate::tag::to_enhanced_lrc)
                            .map(|a| crate::tag::merge_extras(&a, trans, roma)),
                    )
                }
                None => (None, None),
            };
            if let Err(e) = crate::tag::write_tags(&tmp, &tagged, lyric, alrc).await {
                eprintln!("tag: {e:#}");
            }
        }

        // 写标签的同时把文件本身量一遍：下载列表要显示真正下到的音质
        let detected = crate::tag::detect_quality(&tmp);
        let target = dl.reserve_path(&stem, &ext);
        if let Err(e) = std::fs::rename(&tmp, &target) {
            dl.release_path(&target);
            dl.fail(id, format!("无法移动到下载目录：{e}"));
            return Ok(());
        }
        dl.succeed(id, &target, &ext, detected.or(real_quality.clone()));
        Ok(())
    }
}

#[cfg(test)]
mod quality_label_tests {
    use super::*;

    #[test]
    fn tiers_collapse_to_five() {
        // 母带 / Hi-Res 族 / 无损族 / 320k / 其他（含 192k）各归各位
        assert_eq!(tier_of("master"), 0);
        assert_eq!(tier_of("atmos_plus"), 1);
        assert_eq!(tier_of("atmos"), 1);
        assert_eq!(tier_of("hires"), 1);
        assert_eq!(tier_of("flac24bit"), 1);
        assert_eq!(tier_of("wav"), 2);
        assert_eq!(tier_of("flac"), 2);
        assert_eq!(tier_of("320k"), 3);
        assert_eq!(tier_of("192k"), 4);
        assert_eq!(tier_of("128k"), 4);
        // 同名判断用：母带 != 无损，无损 == Hi-Res 族下的 flac24bit 不算同档
        assert_ne!(tier_of("master"), tier_of("flac"));
        assert_eq!(tier_of("hires"), tier_of("flac24bit"));
    }

    const SONG: &str = r#"{"id":"tx_x","name":"某歌","singer":"某人","source":"tx","interval":"04:00",
      "meta":{"qualitys":[
        {"type":"128k","size":"4.10MB"},{"type":"320k","size":"10.20MB"},{"type":"flac","size":"28.90MB"},
        {"type":"flac24bit","size":"74.10MB"},{"type":"master","size":"178.30MB"}],
      "_qualitys":{
        "128k":{"size":"4.10MB"},"320k":{"size":"10.20MB"},"flac":{"size":"28.90MB"},
        "flac24bit":{"size":"74.10MB"},"master":{"size":"178.30MB"}}}}"#;

    fn song() -> MusicInfo {
        serde_json::from_str(SONG).unwrap()
    }

    #[test]
    fn parses_lx_size_strings() {
        assert_eq!(parse_size("178.30MB"), (178.30f64 * 1_048_576.0) as u64);
        assert_eq!(parse_size("4.10MB"), (4.10f64 * 1_048_576.0) as u64);
        assert_eq!(parse_size("0B"), 0);
        assert_eq!(parse_size(""), 0);
    }

    /// 设置 Hi-Res、脚本却把 flac 顶上：按实测体积认成 flac，不再自称 Hi-Res。
    #[test]
    fn recognises_flac_sold_as_hires() {
        let flac_bytes = (28.90f64 * 1_048_576.0) as u64;
        assert_eq!(matched_quality(&song(), "flac24bit", flac_bytes), "flac");
    }

    /// 真给了母带就别改口（体积和元数据对得上）。
    #[test]
    fn keeps_master_when_size_matches() {
        let master = (178.30f64 * 1_048_576.0) as u64;
        assert_eq!(matched_quality(&song(), "master", master), "master");
    }

    /// 跨平台兜底源大小差几个点时不能误判。
    #[test]
    fn tolerates_small_size_skew() {
        let master = (178.30f64 * 1_048_576.0) as u64;
        assert_eq!(matched_quality(&song(), "master", (master as f64 * 0.9) as u64), "master");
        let flac = (28.90f64 * 1_048_576.0) as u64;
        assert_eq!(matched_quality(&song(), "flac", (flac as f64 * 0.95) as u64), "flac");
    }

    /// 量不到体积（流媒体、服务器不给长度）就保持原档位。
    #[test]
    fn keeps_want_when_size_unknown() {
        assert_eq!(matched_quality(&song(), "flac24bit", 0), "flac24bit");
    }

    /// 用户遇到的酷狗那种：点母带/全景声，回的是 8.2MB 的 ogg。按总长和时长
    /// 算出来约 290kbps，就该显示 320K，不能显示母带。
    #[test]
    fn ogg_sold_as_master_reports_real_bitrate() {
        let raw = r#"{"id":"kg_1","name":"白日梦醒","singer":"陈小春","source":"kg","interval":"04:00",
          "meta":{"qualitys":[],"_qualitys":{}}}"#;
        let info: MusicInfo = serde_json::from_str(raw).unwrap();
        assert_eq!(reconcile("master", "ogg", &info, 8_600_000), "320k");
        assert_eq!(reconcile("atmos_plus", "ogg", &info, 8_600_000), "320k");
        // 小一点的 ogg 也要落到对应档
        assert_eq!(reconcile("master", "ogg", &info, 3_600_000), "128k");
    }

    #[test]
    fn interval_parses() {
        assert_eq!(interval_secs("04:29"), 269);
        assert_eq!(interval_secs("4:29"), 269);
        assert_eq!(interval_secs("269"), 269);
        assert_eq!(interval_secs(""), 0);
    }

    /// 体积写全的歌不必额外探测（省掉一次请求）。
    #[test]
    fn only_probes_when_size_is_missing() {
        let full = song();
        assert!(!looks_downgradable(&full, "flac24bit"));
        assert!(!looks_downgradable(&full, "master"));
        assert!(!looks_downgradable(&full, "320k"));
        let raw = r#"{"id":"tx_z2","name":"老歌","singer":"s","source":"tx","interval":"04:00",
          "meta":{"qualitys":[{"type":"flac","size":"28.90MB"},{"type":"flac24bit"}],
          "_qualitys":{"flac":{"size":"28.90MB"},"flac24bit":{}}}}"#;
        let sparse: MusicInfo = serde_json::from_str(raw).unwrap();
        assert!(looks_downgradable(&sparse, "flac24bit"));
        assert!(!looks_downgradable(&sparse, "flac"));
    }

    /// 酷狗这种整张表都不带体积的：探了也没参照物，别白花一次请求，直接信脚本。
    #[test]
    fn kg_style_without_any_size_is_not_probed() {
        let raw = r#"{"id":"kg_x","name":"某歌","singer":"s","source":"kg","interval":"04:00",
          "meta":{"qualitys":[{"type":"128k"},{"type":"320k"},{"type":"flac"},{"type":"master"}],
          "_qualitys":{"128k":{},"320k":{},"flac":{},"master":{}}}}"#;
        let info: MusicInfo = serde_json::from_str(raw).unwrap();
        assert!(!looks_downgradable(&info, "master"));
        assert!(!looks_downgradable(&info, "flac"));
        // 而且就算硬探了，也不会瞎改口
        assert_eq!(matched_quality(&info, "master", 170_000_000), "master");
    }

    /// 整张表都没体积（列表接口常见）就没法比对，保持原档位。
    #[test]
    fn keeps_want_when_meta_has_no_size_at_all() {
        let raw = r#"{"id":"tx_y","name":"n","singer":"s","source":"tx","interval":"04:00",
          "meta":{"qualitys":[{"type":"flac24bit"},{"type":"flac"}],"_qualitys":{"flac24bit":{},"flac":{}}}}"#;
        let info: MusicInfo = serde_json::from_str(raw).unwrap();
        assert_eq!(matched_quality(&info, "flac24bit", 30_000_000), "flac24bit");
    }

    /// 用户实际遇到的那种：设置 Hi-Res，这首歌的 Hi-Res 那一档连体积都没有
    /// （菜单里那行是空的），脚本拿 flac 顶上 —— 要认成 flac。
    #[test]
    fn recognises_hires_level_without_size() {
        let raw = r#"{"id":"tx_z","name":"老歌","singer":"某人","source":"tx","interval":"04:00",
          "meta":{"qualitys":[
            {"type":"128k","size":"4.10MB"},{"type":"320k","size":"10.20MB"},
            {"type":"flac","size":"28.90MB"},{"type":"flac24bit"}],
          "_qualitys":{
            "128k":{"size":"4.10MB"},"320k":{"size":"10.20MB"},
            "flac":{"size":"28.90MB"},"flac24bit":{}}}}"#;
        let info: MusicInfo = serde_json::from_str(raw).unwrap();
        let flac = (28.90f64 * 1_048_576.0) as u64;
        assert_eq!(matched_quality(&info, "flac24bit", flac), "flac");
    }
}
