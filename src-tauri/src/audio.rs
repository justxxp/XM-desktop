//! 轻量模式的播放后端。
//!
//! 正常模式下声音由 webview 里的 `<audio>` 出；轻量模式把主窗口整个销毁，声音改由
//! 这里出。cpal 的输出流不是 `Send`（Windows 上是 WASAPI COM 对象），所以整条链路
//! 都关在一个专用线程里：外面只通过 channel 发命令、读状态快照，不碰 `Sink`。
//!
//! 取链复用 `Service::music_url`（多源自适应、超时、回退都在里面），音频优先用播放
//! 缓存（`audiocache`），没命中就照下载那条路拉成文件再喂解码器——这样 seek 是准的，
//! 也省掉「边下边解」里那套环形缓冲的复杂度。

use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use lx_core::MusicInfo;
use lx_service::download::{self, CancelFlag};
use lx_service::Service;
use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};
use serde::Serialize;

/// 状态轮询节奏：进度、是否播完、缓冲中，全靠它。
const TICK: Duration = Duration::from_millis(250);
/// 一首歌最长等多久取链 + 落盘（慢速源也别把线程堵死）。
const FETCH_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub playing: bool,
    pub loading: bool,
    pub index: i64,
    pub total: usize,
    pub name: String,
    pub singer: String,
    pub position: f64,
    pub duration: f64,
    pub error: String,
}

pub enum Cmd {
    /// 换队列并从 index 开始放（quality 是这条链路的音质，和播放设置同源；
    /// volume 必须一起带过来 —— rodio 的 Sink 默认是 1.0，不传就会比界面里设置的
    /// 音量响一大截，真机上表现为「一进轻量模式声音突然变大」）。
    ///
    /// 最后那个 `paused`：交接时如果界面本来就是暂停的，加载完必须立刻停住。
    /// 不传的话 rodio 的 Sink 一 append 就开始放 —— 表现为「暂停着最小化，进了
    /// 轻量模式自己唱起来」，也就是之前的那个 bug。
    Play(Vec<MusicInfo>, i64, String, f32, bool),
    /// 轻量模式下调音量（0–1，和 webview 的 audio.volume 同一量纲）
    Volume(f32),
    Toggle,
    Next,
    Prev,
    Seek(f64),
    Stop,
}

pub struct Lite {
    tx: mpsc::Sender<Cmd>,
    state: Arc<Mutex<Status>>,
    queue: Arc<Mutex<Vec<MusicInfo>>>,
}

impl Lite {
    pub fn new(svc: Arc<Service>, dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let state = Arc::new(Mutex::new(Status::default()));
        let queue = Arc::new(Mutex::new(Vec::new()));
        let st = Arc::clone(&state);
        let qu = Arc::clone(&queue);
        let _ = std::fs::create_dir_all(&dir);
        std::thread::Builder::new()
            .name("xm-lite-audio".into())
            .spawn(move || run(svc, dir, rx, st, qu))
            .ok();
        Self { tx, state, queue }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn status(&self) -> Status {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn queue(&self) -> Vec<MusicInfo> {
        self.queue.lock().map(|q| q.clone()).unwrap_or_default()
    }
}

fn run(svc: Arc<Service>, dir: PathBuf, rx: mpsc::Receiver<Cmd>, state: Arc<Mutex<Status>>, queue: Arc<Mutex<Vec<MusicInfo>>>) {
    let mut eng = Engine {
        svc,
        dir,
        out: None,
        sink: None,
        queue: Vec::new(),
        idx: -1,
        quality: "320k".to_string(),
        volume: 1.0,
        loading: false,
        duration: 0.0,
    };

    loop {
        // 有命令就执行；没命令也每 250ms 醒一次，把进度刷出去、看有没有播完
        match rx.recv_timeout(TICK) {
            Ok(cmd) => match cmd {
                Cmd::Play(list, index, quality, volume, paused) => {
                    eng.quality = if quality.is_empty() { "320k".to_string() } else { quality };
                    eng.volume = volume.clamp(0.0, 1.0);
                    eng.queue = list;
                    *queue.lock().unwrap() = eng.queue.clone();
                    {
                        let mut s = state.lock().unwrap();
                        s.loading = true;
                        s.error.clear();
                        s.total = eng.queue.len();
                    }
                    eng.idx = if eng.queue.is_empty() { -1 } else { index.max(0) };
                    if let Err(e) = eng.play_index(eng.idx) {
                        state.lock().unwrap().error = e;
                    }
                    // 交接过来时界面上是暂停：加载完就别出声，等托盘/界面上再按播放
                    if paused {
                        eng.pause();
                    }
                }
                Cmd::Volume(v) => {
                    eng.volume = v.clamp(0.0, 1.0);
                    if let Some(s) = &eng.sink {
                        s.set_volume(eng.volume);
                    }
                }
                Cmd::Toggle => {
                    eng.toggle();
                }
                Cmd::Next => {
                    if let Err(e) = eng.step(1) {
                        state.lock().unwrap().error = e;
                    }
                }
                Cmd::Prev => {
                    if let Err(e) = eng.step(-1) {
                        state.lock().unwrap().error = e;
                    }
                }
                Cmd::Seek(pos) => {
                    eng.seek(pos);
                }
                Cmd::Stop => {
                    eng.stop();
                    *queue.lock().unwrap() = Vec::new();
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // 放完了就自动下一首（最后一首循环回第一首，和播放器的顺序播放一致）
        if eng.finished() {
            let _ = eng.step(1);
        }
        publish(&eng, &state);
    }
}

fn publish(eng: &Engine, state: &Arc<Mutex<Status>>) {
    let mut s = state.lock().unwrap();
    let current = if eng.idx >= 0 { eng.queue.get(eng.idx as usize) } else { None };
    s.playing = eng.is_playing();
    s.loading = eng.loading;
    s.index = eng.idx;
    s.total = eng.queue.len();
    s.name = current.map(|m| m.name.clone()).unwrap_or_default();
    s.singer = current.map(|m| m.singer.clone()).unwrap_or_default();
    s.position = eng.position();
    s.duration = eng.duration;
}

struct Engine {
    svc: Arc<Service>,
    dir: PathBuf,
    out: Option<OutputStream>,
    sink: Option<Sink>,
    queue: Vec<MusicInfo>,
    idx: i64,
    quality: String,
    /// 0–1，和界面音量滑块同一量纲（Sink 默认 1.0，必须显式同步）
    volume: f32,
    /// 正在取链/下载：界面据此显示「缓冲中」
    loading: bool,
    /// 当前这首的总时长（解码器报的，秒）
    duration: f64,
}

impl Engine {
    fn is_playing(&self) -> bool {
        self.sink.as_ref().map(|s| !s.empty() && !s.is_paused()).unwrap_or(false)
    }

    fn finished(&self) -> bool {
        self.sink.as_ref().map(|s| s.empty()).unwrap_or(false)
    }

    fn position(&self) -> f64 {
        self.sink.as_ref().map(|s| s.get_pos().as_secs_f64()).unwrap_or(0.0)
    }

    fn toggle(&mut self) {
        if let Some(s) = &self.sink {
            if s.is_paused() {
                s.play();
            } else {
                s.pause();
            }
        }
    }

    fn pause(&mut self) {
        if let Some(s) = &self.sink {
            s.pause();
        }
    }

    fn stop(&mut self) {
        if let Some(s) = self.sink.take() {
            s.stop();
        }
        self.idx = -1;
        self.queue.clear();
    }

    fn seek(&mut self, pos: f64) {
        if let Some(s) = &self.sink {
            let _ = s.try_seek(Duration::from_secs_f64(pos.max(0.0)));
        }
    }

    fn step(&mut self, delta: i64) -> Result<(), String> {
        if self.queue.is_empty() {
            return Err("队列为空".into());
        }
        let n = self.queue.len() as i64;
        let next = (self.idx.max(0) + delta).rem_euclid(n);
        self.play_index(next)
    }

    fn play_index(&mut self, index: i64) -> Result<(), String> {
        if self.queue.is_empty() {
            return Err("队列为空".into());
        }
        let n = self.queue.len() as i64;
        let i = index.rem_euclid(n);
        let info = self.queue[i as usize].clone();
        self.loading = true;

        let path = self.fetch(&info).map_err(|e| {
            self.loading = false;
            e
        })?;
        let file = std::fs::File::open(&path).map_err(|e| format!("打不开音频文件：{e}"))?;
        let src = Decoder::try_from(file).map_err(|e| format!("解码失败：{e}"))?;

        if self.out.is_none() {
            self.out = Some(
                OutputStreamBuilder::open_default_stream()
                    .map_err(|e| format!("音频设备打不开：{e}"))?,
            );
        }
        let out = self.out.as_ref().ok_or_else(|| "音频设备不可用".to_string())?;
        let dur = src.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);
        if let Some(old) = self.sink.take() {
            old.stop();
        }
        let sink = Sink::connect_new(out.mixer());
        sink.set_volume(self.volume);
        sink.append(src);
        self.sink = Some(sink);
        self.idx = i;
        self.loading = false;
        self.duration = dur;
        Ok(())
    }

    /// 取一份能直接喂解码器的本地文件：先查播放缓存，没有再取链下载。
    fn fetch(&mut self, info: &MusicInfo) -> Result<PathBuf, String> {
        // exact = false：这里是按设置档位播放，允许拿「最接近的档位」的缓存顶上
        // （手动选档走 requalify 那条路，那边才是 exact = true）
        if let Some(hit) = self.svc.audio_cache().lookup(&info.id, &self.quality, false) {
            let p = PathBuf::from(&hit.path);
            if p.is_file() {
                return Ok(p);
            }
        }
        let got = tauri::async_runtime::block_on(self.svc.music_url(info, &self.quality))
            .map_err(|e| format!("取链失败：{e}"))?;
        let url = got
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if url.is_empty() {
            return Err("源返回了空链接".into());
        }
        if download::is_playlist_url(&url) {
            return Err("该源只给流式播放列表（m3u8/mpd），暂不支持".into());
        }

        // 歌曲 id 来自各家平台，可能带 / : 之类的字符，落盘前先洗一遍
        let safe: String = info
            .id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let part = self.dir.join(format!("{}.part", safe));
        let flag: CancelFlag = Arc::new(|| false);
        let fetched = tauri::async_runtime::block_on(async {
            tokio::time::timeout(
                FETCH_TIMEOUT,
                download::fetch_to_part(&url, &part, &flag, 0, |_, _| {}),
            )
            .await
        });
        let mime = match fetched {
            Ok(Ok(m)) => m,
            Ok(Err(e)) => return Err(format!("下载失败：{e}")),
            Err(_) => return Err("取音频超时".into()),
        };
        let ext = download::ext_for_mime(&mime);
        let named = self.dir.join(format!("{}.{ext}", safe));
        std::fs::rename(&part, &named).map_err(|e| format!("落盘失败：{e}"))?;
        Ok(named)
    }
}
