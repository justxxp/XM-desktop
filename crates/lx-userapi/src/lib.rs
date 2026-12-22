//! Runs LX Music custom source scripts ("自定义源") in a QuickJS sandbox.
//!
//! The script sees the same `globalThis.lx` API as in LX Music desktop v2
//! (`request`, `send`, `on`, `utils.crypto/buffer/zlib`, `currentScriptInfo`,
//! `version`, `env`). It has no file system, no DOM and no network other than
//! `lx.request`, which goes through the shared Rust HTTP client.
//!
//! Each loaded script owns one OS thread with its own QuickJS runtime. Timers and
//! HTTP replies are posted back to that thread as messages.

mod natives;

use lx_core::{anyhow, bail, MusicInfo, Result};
use natives::Natives;
use rquickjs::{context::EvalOptions, Context, Ctx, Function, Object, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const BUFFER_JS: &str = include_str!("js/buffer.js");
const PRELUDE_JS: &str = include_str!("js/prelude.js");

const ALL_SOURCES: [&str; 6] = ["kw", "kg", "tx", "wy", "mg", "local"];
/// 允许脚本声明的音质档位（老版本洛雪只有前四档，新版扩充到母带/全景声）。
/// 这里必须和 `lx_service::userapi::QUALITY_ORDER` 同一套，否则脚本明明声明了
/// `master`，能力表里却被裁掉，后端就永远不敢向它要母带 —— 这就是「CY 能放母带、
/// XM 只能拿到 Hi-Res」的直接原因。顺序仍按从低到高，读取方自己排序。
const QUALITYS: [&str; 11] = ["128k", "192k", "320k", "flac", "ape", "wav", "flac24bit", "hires", "atmos", "atmos_plus", "master"];
const INIT_TIMEOUT: Duration = Duration::from_secs(20);
const SLICE_LIMIT: Duration = Duration::from_secs(10);

/// Header comment of a custom source script (`@name`, `@version`, ...).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScriptMeta {
    pub name: String,
    pub description: String,
    pub version: String,
    pub author: String,
    pub homepage: String,
}

/// Parses the leading `/* ... */` block like LX `parseScriptInfo`.
pub fn parse_script_info(script: &str) -> Result<ScriptMeta> {
    let head = regex::Regex::new(r"^/\*[\s\S]+?\*/")?
        .find(script.trim_start_matches('\u{feff}'))
        .ok_or_else(|| anyhow!("无效的自定义源文件：开头缺少 /* @name ... */ 注释"))?;
    let line_rx = regex::Regex::new(r"^\s?\*\s?@(\w+)\s(.+)$")?;
    let mut m = ScriptMeta::default();
    for line in head.as_str().lines() {
        let Some(c) = line_rx.captures(line.trim_end_matches('\r')) else { continue };
        let v = c[2].trim().to_string();
        let cut = |s: String, n: usize| s.chars().take(n).collect::<String>();
        match &c[1] {
            "name" => m.name = cut(v, 24),
            "description" => m.description = cut(v, 36),
            "author" => m.author = cut(v, 56),
            "homepage" => m.homepage = cut(v, 1024),
            "version" => m.version = cut(v, 36),
            _ => {}
        }
    }
    if m.name.is_empty() {
        m.name = format!("user_api_{}", lx_core::util::now_ms());
    }
    Ok(m)
}

/// What one platform of the script supports after LX's filtering.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCaps {
    #[serde(rename = "type")]
    pub ty: String,
    pub actions: Vec<String>,
    pub qualitys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAlert {
    pub log: String,
    pub update_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InitInfo {
    pub sources: BTreeMap<String, SourceCaps>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub level: String,
    pub message: String,
}

pub(crate) enum Msg {
    Http { id: u64, result: std::result::Result<HttpReply, String> },
    Timer { id: u64 },
    Request { key: u64, payload: String, reply: oneshot::Sender<std::result::Result<Value, String>> },
    Stop,
}

pub(crate) struct HttpReply {
    pub status: u16,
    pub status_text: String,
    pub headers_json: String,
    pub body_b64: String,
}

/// Things the JS thread reports back.
#[derive(Default)]
pub(crate) struct Shared {
    pub alert: Option<UpdateAlert>,
    pub logs: Vec<LogLine>,
}

/// A running custom source.
pub struct UserApiRuntime {
    tx: mpsc::Sender<Msg>,
    next_key: AtomicU64,
    shared: Arc<Mutex<Shared>>,
    pub meta: ScriptMeta,
    pub init: InitInfo,
}

impl Drop for UserApiRuntime {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
    }
}

impl UserApiRuntime {
    /// Loads the script and waits for its `lx.send('inited', ...)`.
    pub async fn start(script: String, meta: ScriptMeta, handle: tokio::runtime::Handle) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let (init_tx, init_rx) = oneshot::channel::<std::result::Result<Value, String>>();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let thread_tx = tx.clone();
        let thread_shared = shared.clone();
        let meta_json = serde_json::json!({
            "name": meta.name, "description": meta.description, "version": meta.version,
            "author": meta.author, "homepage": meta.homepage, "rawScript": script,
        })
        .to_string();
        std::thread::Builder::new()
            .name(format!("userapi-{}", meta.name))
            .stack_size(8 * 1024 * 1024)
            .spawn(move || run_thread(script, meta_json, rx, thread_tx, init_tx, thread_shared, handle))?;

        let raw = tokio::time::timeout(INIT_TIMEOUT, init_rx)
            .await
            .map_err(|_| anyhow!("自定义源初始化超时（{} 秒内未调用 lx.send('inited')）", INIT_TIMEOUT.as_secs()))?
            .map_err(|_| anyhow!("自定义源线程已退出"))?
            .map_err(|e| anyhow!("自定义源初始化失败：{e}"))?;
        let init = filter_init(&raw)?;
        Ok(Self { tx, next_key: AtomicU64::new(1), shared, meta, init })
    }

    /// Sends one `{source, action, info}` request to the script's `request` handler.
    pub async fn request(&self, source: &str, action: &str, info: Value, timeout: Duration) -> Result<Value> {
        let key = self.next_key.fetch_add(1, Ordering::Relaxed);
        let (reply, rx) = oneshot::channel();
        let payload = serde_json::json!({ "source": source, "action": action, "info": info }).to_string();
        self.tx.send(Msg::Request { key, payload, reply }).map_err(|_| anyhow!("自定义源已停止"))?;
        tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| anyhow!("自定义源请求超时"))?
            .map_err(|_| anyhow!("自定义源已停止"))?
            .map_err(|e| anyhow!("{e}"))
    }

    /// Resolves a playable URL, validated as in LX (`http(s)`, ≤ 2048 chars).
    pub async fn music_url(&self, info: &MusicInfo, quality: &str) -> Result<String> {
        self.music_url_timed(info, quality, Duration::from_secs(30)).await
    }

    /// Same as [`Self::music_url`] with a caller-chosen timeout (failover uses a short one).
    pub async fn music_url_timed(&self, info: &MusicInfo, quality: &str, timeout: Duration) -> Result<String> {
        let caps = self
            .init
            .sources
            .get(&info.source)
            .ok_or_else(|| anyhow!("当前自定义源不支持「{}」平台", info.source))?;
        if !caps.actions.iter().any(|a| a == "musicUrl") {
            bail!("当前自定义源不支持获取「{}」的播放链接", info.source);
        }
        let v = self
            .request(&info.source, "musicUrl", serde_json::json!({ "type": quality, "musicInfo": info.to_old(Some(quality)) }), timeout)
            .await?;
        match v {
            Value::String(s) if s.len() <= 2048 && (s.starts_with("http://") || s.starts_with("https://")) => Ok(s),
            _ => bail!("自定义源返回的链接无效"),
        }
    }

    pub fn update_alert(&self) -> Option<UpdateAlert> {
        self.shared.lock().ok()?.alert.clone()
    }

    /// Takes the script's console output so far.
    pub fn take_logs(&self) -> Vec<LogLine> {
        self.shared.lock().map(|mut s| std::mem::take(&mut s.logs)).unwrap_or_default()
    }
}

/// LX `handleInit`: keep only known platforms, `type: music`, known actions/qualities.
fn filter_init(raw: &Value) -> Result<InitInfo> {
    let sources = raw.get("sources").and_then(Value::as_object).ok_or_else(|| anyhow!("Missing required parameter init info"))?;
    let mut out = InitInfo::default();
    for src in ALL_SOURCES {
        let Some(s) = sources.get(src) else { continue };
        if s.get("type").and_then(Value::as_str) != Some("music") {
            continue;
        }
        let list = |k: &str| -> Vec<String> {
            s.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
        };
        let user_actions = list("actions");
        let user_q = list("qualitys");
        let allowed_actions: &[&str] = if src == "local" { &["musicUrl", "lyric", "pic"] } else { &["musicUrl"] };
        let qualitys: Vec<String> =
            if src == "local" { vec![] } else { QUALITYS.iter().filter(|q| user_q.iter().any(|u| u == *q)).map(|q| q.to_string()).collect() };
        out.sources.insert(
            src.to_string(),
            SourceCaps {
                ty: "music".into(),
                actions: allowed_actions.iter().filter(|a| user_actions.iter().any(|u| u == *a)).map(|a| a.to_string()).collect(),
                qualitys,
            },
        );
    }
    Ok(out)
}

fn exception_text(ctx: &Ctx<'_>, err: rquickjs::Error) -> String {
    if matches!(err, rquickjs::Error::Exception) {
        let v = ctx.catch();
        if let Some(ex) = v.as_exception() {
            let msg = ex.message().unwrap_or_default();
            return msg.trim_start_matches("Uncaught Error: ").to_string();
        }
        if let Some(s) = v.as_string().and_then(|s| s.to_string().ok()) {
            return s;
        }
        return format!("{v:?}");
    }
    err.to_string()
}

fn run_thread(
    script: String,
    meta_json: String,
    rx: mpsc::Receiver<Msg>,
    tx: mpsc::Sender<Msg>,
    init_tx: oneshot::Sender<std::result::Result<Value, String>>,
    shared: Arc<Mutex<Shared>>,
    handle: tokio::runtime::Handle,
) {
    let init_tx = std::rc::Rc::new(std::cell::RefCell::new(Some(init_tx)));
    let fail_init = {
        let init_tx = init_tx.clone();
        move |msg: String| {
            if let Some(t) = init_tx.borrow_mut().take() {
                let _ = t.send(Err(msg));
            }
        }
    };

    let rt = match Runtime::new() {
        Ok(rt) => rt,
        Err(e) => return fail_init(e.to_string()),
    };
    rt.set_memory_limit(256 * 1024 * 1024);
    rt.set_max_stack_size(4 * 1024 * 1024);
    // Stop runaway synchronous code: each slice of JS work gets SLICE_LIMIT.
    let slice_start = Arc::new(Mutex::new(Instant::now()));
    {
        let s = slice_start.clone();
        rt.set_interrupt_handler(Some(Box::new(move || s.lock().map(|t| t.elapsed() > SLICE_LIMIT).unwrap_or(false))));
    }
    let ctx = match Context::full(&rt) {
        Ok(c) => c,
        Err(e) => return fail_init(e.to_string()),
    };

    let pending_replies: std::rc::Rc<std::cell::RefCell<HashMap<u64, oneshot::Sender<std::result::Result<Value, String>>>>> = Default::default();
    let natives = Natives { tx: tx.clone(), handle, shared: shared.clone(), init_tx: init_tx.clone(), replies: pending_replies.clone(), aborts: Default::default() };

    let mut opts = EvalOptions::default();
    opts.strict = false;
    opts.global = true;
    opts.filename = Some("user-api.js".into());

    let setup = ctx.with(|ctx| -> std::result::Result<(), String> {
        let g = ctx.globals();
        natives.install(&ctx).map_err(|e| exception_text(&ctx, e))?;
        g.set("__lx_meta", meta_json.as_str()).map_err(|e| e.to_string())?;
        ctx.eval::<(), _>(BUFFER_JS).map_err(|e| format!("buffer: {}", exception_text(&ctx, e)))?;
        ctx.eval::<(), _>(PRELUDE_JS).map_err(|e| format!("prelude: {}", exception_text(&ctx, e)))?;
        *slice_start.lock().unwrap() = Instant::now();
        ctx.eval_with_options::<(), _>(script.as_str(), opts).map_err(|e| exception_text(&ctx, e))?;
        drain(&ctx);
        Ok(())
    });
    if let Err(e) = setup {
        return fail_init(e);
    }

    let deadline = Instant::now() + INIT_TIMEOUT;
    loop {
        let msg = if init_tx.borrow().is_some() {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(m) => m,
                Err(mpsc::RecvTimeoutError::Timeout) => return fail_init("初始化超时".into()),
                Err(_) => return,
            }
        } else {
            match rx.recv() {
                Ok(m) => m,
                Err(_) => return,
            }
        };
        if matches!(msg, Msg::Stop) {
            return;
        }
        *slice_start.lock().unwrap() = Instant::now();
        let res = ctx.with(|ctx| -> std::result::Result<(), String> {
            let host: Object = ctx.globals().get("__lx_host").map_err(|e| e.to_string())?;
            let r = match msg {
                Msg::Timer { id } => host.get::<_, Function>("fireTimer").and_then(|f| f.call::<_, ()>((id as f64,))),
                Msg::Http { id, result } => host.get::<_, Function>("httpDone").and_then(|f| match result {
                    Ok(h) => f.call::<_, ()>((id as f64, h.status as f64, h.status_text, h.headers_json, h.body_b64, None::<String>)),
                    Err(e) => f.call::<_, ()>((id as f64, 0f64, String::new(), "{}".to_string(), String::new(), Some(e))),
                }),
                Msg::Request { key, payload, reply } => {
                    pending_replies.borrow_mut().insert(key, reply);
                    host.get::<_, Function>("handleRequest").and_then(|f| f.call::<_, ()>((key as f64, payload)))
                }
                Msg::Stop => Ok(()),
            };
            let r = r.map_err(|e| exception_text(&ctx, e));
            drain(&ctx);
            r
        });
        if let Err(e) = res {
            natives::push_log(&shared, "error", &e);
            if init_tx.borrow().is_some() {
                return fail_init(e);
            }
        }
    }
}

fn drain(ctx: &Ctx<'_>) {
    // A throwing job only rejects its own promise chain; keep running the rest.
    for _ in 0..10_000 {
        match ctx.drain_jobs() {
            Ok(()) => return,
            Err(_) => continue,
        }
    }
}
