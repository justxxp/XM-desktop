mod audio;

use lx_service::Service;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tauri::http::{header, Response, StatusCode};
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};

/// 最小化后自动进轻量模式的等待秒数（0 = 关闭）。照 Clash Verge 的
/// `auto_light_weight_minutes`：前端设置一变就推过来，看门狗每秒读一次。
static AUTO_LITE_SECS: AtomicU64 = AtomicU64::new(3 * 60);

/// 主窗口在 tauri.conf.json 里挂的 additionalBrowserArgs。
/// WebView2 的 Environment 是「按 user data 目录单例」的，参数只在第一个窗口创建时生效，
/// 之后再用不同的参数去建第二个 webview 会直接失败：HRESULT 0x8007139F（ERROR_INVALID_STATE）。
/// 所以桌面歌词窗口必须传一模一样的字符串（顺序也不能变），否则歌词窗口建不出来。
const BROWSER_ARGS: &str = "--disable-background-timer-throttling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding";

/// 看门狗：主窗口最小化满 N 秒就自动进轻量。
///
/// 为什么用轮询 `is_minimized()` 而不是监听窗口事件：最小化在 Windows 上不保证
/// 发 `Resized`，从最小化还原也可能没有事件；一次 Win32 查询每秒一次，代价可以忽略，
/// 状态却是确定的。要进度、要队列都只有前端知道，所以到点只发 `tray-lite`，
/// 由前端把队列/进度/音量交给 Rust 播放器后再销毁自己（和托盘菜单那条路完全一样）。
fn spawn_lite_watchdog(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut armed: Option<std::time::Instant> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let secs = AUTO_LITE_SECS.load(Ordering::Relaxed);
            let Some(w) = app.get_webview_window("main") else {
                armed = None;
                continue;
            };
            if secs == 0 || !w.is_minimized().unwrap_or(false) {
                armed = None;
                continue;
            }
            let since = *armed.get_or_insert_with(std::time::Instant::now);
            if since.elapsed().as_secs() >= secs {
                armed = None;
                // 带 auto:true —— 自动进入和手动点菜单在托盘上是两个不同的语义：
                // 手动画勾 = 连桌面歌词一起收（纯轻量）；自动 = 开着桌面歌词就留成「仅桌面歌词」。
                let _ = app.emit("tray-lite", serde_json::json!({ "auto": true }));
                // 兜底：前端在最小化状态下可能被后台节流，交接拖太久。
                // 等 6 秒窗口还在就自己拆掉 —— 宁可断声（用户已经把界面收起来了）
                // 也要把两三百兆还回去，否则「自动轻量」形同虚设。
                let h = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(6));
                    let Some(w) = h.get_webview_window("main") else { return };
                    if !w.is_minimized().unwrap_or(false) {
                        return;
                    }
                    let hh = h.clone();
                    let _ = h.run_on_main_thread(move || {
                        if let Some(w) = hh.get_webview_window("main") {
                            let _ = w.destroy();
                        }
                        let f = hh.state::<AppFlags>();
                        f.lite.store(true, Ordering::Relaxed);
                        // 前端没赶上交接时，桌面歌词窗可能还留着 —— 把它认成「仅桌面歌词」，
                        // 时间泵才会接管，否则那个窗口还挂着却永远停在原地。
                        if hh.get_webview_window("lyrics").is_some() {
                            f.lyrics_only.store(true, Ordering::Relaxed);
                        }
                        refresh_tray_menu(&hh);
                    });
                });
            }
        }
    });
}

struct AppFlags {
    quitting: AtomicBool,
    /// 「仅桌面歌词」：主窗口被销毁、桌面歌词窗口留着。
    /// 和 `lite` 的区别只在桌面歌词留不留 —— 两者都要靠显式标记记，理由见 `lite` 的注释。
    lyrics_only: AtomicBool,
    /// 是不是在轻量模式里。
    ///
    /// 别用 `!has_main()` 现算：`destroy()` 只是把销毁任务投递给主线程的事件循环，
    /// 回到托盘菜单构建那一刻窗口可能还挂在管理器里，算出来永远是 false ——
    /// 这就是「进了轻量模式，托盘菜单却没有对勾」的原因。改成显式标记。
    lite: AtomicBool,
}

/// 前端推过来的一个歌单：菜单只用到 id/name，轻量模式要在没有 webview 的情况下
/// 开播，所以歌曲内容也一起存着。
#[derive(serde::Deserialize)]
struct TrayEntry {
    id: String,
    name: String,
    #[serde(default)]
    songs: Vec<lx_core::MusicInfo>,
}

/// 托盘「播放列表」子菜单的数据源。轻量模式把主窗口销毁后，这里就是唯一的
/// 歌单图鉴：点菜单项直接从 `songs` 里取队列开播。
struct TrayStore {
    lists: std::sync::Mutex<Vec<(String, String)>>,
    songs: std::sync::Mutex<std::collections::HashMap<String, Vec<lx_core::MusicInfo>>>,
    /// 轻量模式的取链音质（跟着播放设置走，前端推过来）
    quality: std::sync::Mutex<String>,
    /// 轻量模式的音量（同源播放设置；不跟着推的话托盘点歌单开播会跳回 1.0）
    volume: std::sync::Mutex<f32>,
}

impl Default for TrayStore {
    fn default() -> Self {
        Self {
            lists: Default::default(),
            songs: Default::default(),
            quality: Default::default(),
            // 音量默认 1.0，不能吃 f32 的 0.0 —— 前端还没推过就点托盘歌单会静音
            volume: std::sync::Mutex::new(1.0),
        }
    }
}

impl TrayStore {
    fn lists(&self) -> Vec<(String, String)> {
        self.lists.lock().map(|v| v.clone()).unwrap_or_default()
    }
    fn volume(&self) -> f32 {
        self.volume.lock().map(|v| *v).unwrap_or(1.0)
    }
    fn songs_of(&self, id: &str) -> Vec<lx_core::MusicInfo> {
        self.songs.lock().ok().and_then(|m| m.get(id).cloned()).unwrap_or_default()
    }
    fn quality(&self) -> String {
        self.quality.lock().map(|q| q.clone()).unwrap_or_default()
    }
}

/// 整个托盘菜单。歌单是动态的，所以每次变化都整份重建（托盘菜单没有局部更新）。
fn tray_menu(app: &tauri::AppHandle, lists: &[(String, String)]) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "open", "显示 XM", true, None::<&str>)?;
    let play = MenuItem::with_id(app, "play", "播放 / 暂停", true, None::<&str>)?;
    let next = MenuItem::with_id(app, "next", "下一首", true, None::<&str>)?;
    let prev = MenuItem::with_id(app, "prev", "上一首", true, None::<&str>)?;

    let mut pls: Vec<MenuItem<tauri::Wry>> = Vec::new();
    if lists.is_empty() {
        pls.push(MenuItem::with_id(app, "pl:none", "（还没有歌单）", false, None::<&str>)?);
    } else {
        for (id, name) in lists {
            pls.push(MenuItem::with_id(app, format!("pl:{id}"), name.as_str(), true, None::<&str>)?);
        }
    }
    let pl_refs: Vec<&dyn IsMenuItem<tauri::Wry>> =
        pls.iter().map(|i| i as &dyn IsMenuItem<tauri::Wry>).collect();
    let playlists = Submenu::with_items(app, "播放列表", true, &pl_refs)?;

    // 轻量模式：勾选状态看显式标记（见 AppFlags::lite 的注释，不能拿 has_main 现问）。
    // 和 Clash Verge 一样，右键菜单一眼能看出来现在是不是轻量模式。
    // 两个勾互斥：「仅桌面歌词」本身就是轻量态的一种，勾了它就别再勾「轻量模式」，
    // 否则菜单一眼看不出现在到底在哪一层。
    let in_lyrics_only = app.state::<AppFlags>().lyrics_only.load(Ordering::Relaxed);
    let in_lite = app.state::<AppFlags>().lite.load(Ordering::Relaxed) && !in_lyrics_only;
    let lite = CheckMenuItem::with_id(app, "lite", "轻量模式", true, in_lite, None::<&str>)?;
    // 「仅桌面歌词」：轻量态下点它 = 只把桌面歌词窗开出来，主窗口不重建
    let lyrics_only =
        CheckMenuItem::with_id(app, "lyrics-only", "仅桌面歌词", true, in_lyrics_only, None::<&str>)?;

    let quit = MenuItem::with_id(app, "quit", "退出 XM", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let sep3 = PredefinedMenuItem::separator(app)?;
    let sep4 = PredefinedMenuItem::separator(app)?;
    Menu::with_items(
        app,
        &[&open_item, &sep, &play, &next, &prev, &sep3, &playlists, &sep4, &lite, &lyrics_only, &sep2, &quit],
    )
}

fn refresh_tray_menu(app: &tauri::AppHandle) {
    let lists = app.state::<TrayStore>().lists();
    if let Ok(menu) = tray_menu(app, &lists) {
        if let Some(tray) = app.tray_by_id("menu-bar") {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

/// 前端推歌单清单（含歌曲内容）：轻量模式下没有 webview 可查，只能靠这份。
#[tauri::command]
fn tray_playlists(
    app: tauri::AppHandle,
    items: Vec<TrayEntry>,
    quality: Option<String>,
    volume: Option<f32>,
) -> Result<(), String> {
    let store = app.state::<TrayStore>();
    let mut lists = Vec::with_capacity(items.len());
    let mut songs = std::collections::HashMap::new();
    for it in items {
        lists.push((it.id.clone(), it.name));
        songs.insert(it.id, it.songs);
    }
    *store.lists.lock().unwrap() = lists;
    *store.songs.lock().unwrap() = songs;
    if let Some(q) = quality {
        if !q.trim().is_empty() {
            *store.quality.lock().unwrap() = q.trim().to_string();
        }
    }
    if let Some(v) = volume {
        *store.volume.lock().unwrap() = v.clamp(0.0, 1.0);
    }
    refresh_tray_menu(&app);
    Ok(())
}

/// 主窗口是否还在。轻量模式把它销毁了，托盘动作就该走 Rust 播放器。
fn has_main(app: &tauri::AppHandle) -> bool {
    app.get_webview_window("main").is_some()
}

/// 轻量模式下把主窗口建回来（托盘「显示 XM」走这条路）。
fn ensure_main(app: &tauri::AppHandle) -> Result<(), String> {
    if has_main(app) {
        show_main(app);
        return Ok(());
    }
    let cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .cloned()
        .ok_or("找不到主窗口配置")?;
    let win = tauri::WebviewWindowBuilder::from_config(app, &cfg)
        .map_err(|e| e.to_string())?
        .build()
        .map_err(|e| e.to_string())?;
    // 主窗口配置是 visible:true，from_config 建出来就显示，首帧底色由 index.html 内联，
    // 不再需要在这里补 show。
    let _ = win;
    // 窗口建回来 = 已经不在轻量模式（也不是「仅桌面歌词」），托盘里那项取消打勾
    let flags = app.state::<AppFlags>();
    flags.lite.store(false, Ordering::Relaxed);
    flags.lyrics_only.store(false, Ordering::Relaxed);
    refresh_tray_menu(app);
    Ok(())
}

#[tauri::command]
fn lite_play(
    app: tauri::AppHandle,
    items: Vec<lx_core::MusicInfo>,
    index: i64,
    quality: String,
    volume: Option<f32>,
    paused: Option<bool>,
) -> Result<bool, String> {
    app.state::<audio::Lite>()
        .send(audio::Cmd::Play(items, index, quality, volume.unwrap_or(1.0), paused.unwrap_or(false)));
    Ok(true)
}

#[tauri::command]
fn lite_volume(app: tauri::AppHandle, volume: f32) -> bool {
    app.state::<audio::Lite>().send(audio::Cmd::Volume(volume));
    true
}

#[tauri::command]
fn lite_toggle(app: tauri::AppHandle) -> bool {
    app.state::<audio::Lite>().send(audio::Cmd::Toggle);
    true
}

#[tauri::command]
fn lite_next(app: tauri::AppHandle) -> bool {
    app.state::<audio::Lite>().send(audio::Cmd::Next);
    true
}

#[tauri::command]
fn lite_prev(app: tauri::AppHandle) -> bool {
    app.state::<audio::Lite>().send(audio::Cmd::Prev);
    true
}

#[tauri::command]
fn lite_seek(app: tauri::AppHandle, position: f64) -> bool {
    app.state::<audio::Lite>().send(audio::Cmd::Seek(position));
    true
}

#[tauri::command]
fn lite_stop(app: tauri::AppHandle) -> bool {
    app.state::<audio::Lite>().send(audio::Cmd::Stop);
    true
}

/// 前端设置里的「最小化 N 分钟后自动进轻量」（0 = 关闭）。
#[tauri::command]
fn lite_auto_minutes(minutes: u64) -> bool {
    AUTO_LITE_SECS.store(minutes.saturating_mul(60), Ordering::Relaxed);
    true
}

#[tauri::command]
fn lite_status(app: tauri::AppHandle) -> audio::Status {
    app.state::<audio::Lite>().status()
}

#[tauri::command]
fn lite_queue(app: tauri::AppHandle) -> Vec<lx_core::MusicInfo> {
    app.state::<audio::Lite>().queue()
}

/// 进入轻量模式：把主窗口（连同 webview 进程）销毁，声音交给 Rust 线程。
/// 用 destroy 而不是 close —— close 会走 CloseRequested，被「最小化到任务栏」拦下来。
///
/// 销毁动作必须投递到**主线程**执行（`run_on_main_thread` 只是排队，函数立即返回）：
///  - 直接在这条 IPC 里同步销毁自己，响应会跟着 webview 一起没；
///  - 之前退一步用「后台线程 sleep 260ms 再 destroy」，真机上窗口经常不消失、
///    内存也不降 —— WebView2 的 controller 只在主线程能被正确释放，跨线程销毁
///    会把窗口从列表里摘掉却留下个空壳。
/// Clash Verge 的轻量模式（`core/lightweight.rs` → `WindowManager::destroy_main_window`）
/// 就是直接 `window.destroy()`，区别只在它不需要先交队列 —— 声音本来就在内核进程里。
#[tauri::command]
fn lite_enter(app: tauri::AppHandle) -> Result<bool, String> {
    let handle = app.clone();
    app.run_on_main_thread(move || {
        // 桌面歌词也是独立 webview：不一起拆掉，WebView2 的渲染子进程和显存都留着，
        // 「轻量」就只是个空壳。退出轻量后前端会按开关状态把它重建回来（App.vue onMounted）。
        if let Some(w) = handle.get_webview_window("lyrics") {
            if let Err(e) = w.destroy() {
                eprintln!("lite destroy lyrics: {e}");
            }
        }
        if let Some(w) = handle.get_webview_window("main") {
            if let Err(e) = w.destroy() {
                eprintln!("lite destroy: {e}");
            }
        }
        // 托盘菜单里的「轻量模式」要跟着打勾；纯轻量不是「仅桌面歌词」，那一项要清掉
        let f = handle.state::<AppFlags>();
        f.lite.store(true, Ordering::Relaxed);
        f.lyrics_only.store(false, Ordering::Relaxed);
        refresh_tray_menu(&handle);
    })
    .map_err(|e| format!("投递销毁任务失败：{e}"))?;
    Ok(true)
}

/// 退出轻量模式：重建主窗口（前端起来后会从 lite_status 把播放接回去）。
#[tauri::command]
fn lite_exit(app: tauri::AppHandle) -> Result<bool, String> {
    ensure_main(&app)?;
    Ok(true)
}

/// 「仅桌面歌词」：把主窗口（连同 webview 进程）销毁，桌面歌词窗口留着。
///
/// 和轻量模式走同一条播放链路（前端先 handOffToLite 把队列交给 Rust 播放器），
/// 区别就是桌面歌词窗口不一起拆。代价是主窗口里推送歌词的那条链路也没了，
/// 所以时间与切歌由 `spawn_lyrics_only_pump` 从 Rust 播放器直接补上。
#[tauri::command]
fn lyrics_only_enter(app: tauri::AppHandle) -> Result<bool, String> {
    let handle = app.clone();
    // 桌面歌词窗这时候常常还没建：开了「暂停隐藏」的话，启动阶段本来就不渲染，
    // 到真正播放才建。以前这里见到窗口不存在就报错，前端只好退成纯轻量 ——
    // 表现就是「自动进后台，桌面歌词跟着没了」。现在现建一个，建不出来才放弃。
    tauri::async_runtime::spawn(async move {
        // 无条件走一遍：窗口不存在就建，存在但藏着（「暂停隐藏」在暂停时把它 hide 了）
        // 就亮出来 —— 以前只在窗口不存在时才建，于是「已存在但隐藏」的情况永远看不见。
        let svc = handle.state::<Arc<Service>>().inner().clone();
        if let Err(e) = open_lyrics_window(handle.clone(), svc, None).await {
            eprintln!("lyrics-only open: {e}");
        }
        if handle.get_webview_window("lyrics").is_none() {
            // 实在建不出来就别把主窗口也杀了，否则用户面前什么都没有
            let f = handle.state::<AppFlags>();
            f.lite.store(false, Ordering::Relaxed);
            f.lyrics_only.store(false, Ordering::Relaxed);
            refresh_tray_menu(&handle);
            return;
        }
        let h = handle.clone();
        let _ = h.clone().run_on_main_thread(move || {
            if let Some(w) = h.get_webview_window("main") {
                if let Err(e) = w.destroy() {
                    eprintln!("lyrics-only destroy: {e}");
                }
            }
            let f = h.state::<AppFlags>();
            f.lite.store(true, Ordering::Relaxed);
            f.lyrics_only.store(true, Ordering::Relaxed);
            refresh_tray_menu(&h);
        });
    });
    Ok(true)
}

#[derive(Clone, serde::Serialize)]
struct DlTimePayload {
    time: i64,
    playing: bool,
}

#[derive(Clone, serde::Serialize)]
struct DlTrackPayload {
    index: i64,
}

/// 「仅桌面歌词」时给歌词窗补数据：主窗口已经销毁，原来 250ms 一次的 dl-time 没人发了，
/// 这里直接从 Rust 播放器读时间推过去（payload 和主窗口发的一模一样，前端不用改）。
/// 曲目序号一变再补一个 dl-track，让歌词窗自己去拉新歌词。
/// 不在这个模式里时每 250ms 只是一次原子读，开销可以忽略。
fn spawn_lyrics_only_pump(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut last = i64::MIN;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            if !app.state::<AppFlags>().lyrics_only.load(Ordering::Relaxed) {
                last = i64::MIN;
                continue;
            }
            if app.get_webview_window("lyrics").is_none() {
                continue;
            }
            let st = app.state::<audio::Lite>().status();
            let _ = app.emit_to(
                "lyrics",
                "dl-time",
                DlTimePayload { time: (st.position * 1000.0).round() as i64, playing: st.playing },
            );
            if st.index != last {
                last = st.index;
                let _ = app.emit_to("lyrics", "dl-track", DlTrackPayload { index: st.index });
            }
        }
    });
}

/// 把主窗口从任何状态拉回前台：隐藏、最小化、被别的窗口压住。
///
/// 这两步缺一不可 —— 只 `show()` 不 `unminimize()`，最小化的窗口永远停在任务栏；
/// 只 `unminimize()` 不 `show()`，`visible:false` 起出来的窗口还是隐身。
/// 从桌面快捷方式第二次启动（single_instance 回调）走的就是这里。
fn restore_main(w: &tauri::WebviewWindow) {
    let _ = w.unminimize();
    let _ = w.show();
    // Windows 的前台锁定：进程没有前台权限时 set_focus 只会让任务栏闪一下。
    // 临时置顶再取消是唯一稳定的绕法。
    #[cfg(target_os = "windows")]
    {
        let _ = w.set_always_on_top(true);
        let _ = w.set_always_on_top(false);
    }
    let _ = w.set_focus();
}

fn show_main(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
        let _ = app.set_dock_visibility(true);
    }
    // 轻量模式是把主窗口 destroy 掉的，这之后 get_webview_window 拿不到东西 ——
    // 以前的实现就什么也不做，表现为「进了轻量模式以后，从桌面快捷方式/托盘都唤不回来，
    // 只能从任务栏那个残留图标点」。所以这里发现窗口没了就重建一个。
    if !has_main(app) {
        if let Err(e) = ensure_main(app) {
            eprintln!("show_main ensure_main: {e}");
            return;
        }
        // 重建的窗口是 visible:false，等前端首帧配色落定自己 show；
        // 万一前端加载慢/出错，1.5s 后强制露脸，不能又变成「点了没反应」
        let h = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let hh = h.clone();
            let _ = h.run_on_main_thread(move || {
                if let Some(w) = hh.get_webview_window("main") {
                    restore_main(&w);
                    refresh_tray_menu(&hh);
                }
            });
        });
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        restore_main(&w);
    }
}

fn hide_to_menu_bar(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app.set_dock_visibility(false);
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
}

// ---------- Windows 任务栏缩略图按钮（上一首 / 播放暂停 / 下一首） ----------
// 走 tauri-plugin-thumbar：它负责 ITaskbarList3 + TaskbarButtonCreated 时机 + WndProc 子类化，
// 我们只提供 4 个 .ico（src-tauri/icons/thumbar/）和状态同步。非 Windows 平台装一个空插件，
// 保持插件列表一致。

#[cfg(target_os = "windows")]
fn thumbar_init<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_thumbar::init()
}

#[cfg(not(target_os = "windows"))]
fn thumbar_init<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::<R>::new("thumbar").build()
}

/// 首次挂上三个按钮。必须在 setup（主线程）里调用。
#[cfg(target_os = "windows")]
fn init_taskbar(app: &tauri::AppHandle) {
    use tauri::Manager;
    use tauri_plugin_thumbar::{Button, ThumbarExt};
    let Some(win) = app.get_webview_window("main") else { return };
    let buttons = vec![
        Button::new(1, "icons/thumbar/previous.ico")
            .tooltip("上一首")
            .event("thumbar:prev"),
        Button::new(2, "icons/thumbar/play.ico")
            .tooltip("播放 / 暂停")
            .event("thumbar:toggle"),
        Button::new(3, "icons/thumbar/next.ico")
            .tooltip("下一首")
            .event("thumbar:next"),
    ];
    if let Err(e) = app.thumbar().initialize(&win, buttons, None) {
        eprintln!("thumbar init: {e}");
    }
}

#[cfg(not(target_os = "windows"))]
fn init_taskbar(_app: &tauri::AppHandle) {}

/// 前端在播放状态变化时推一次：换播放/暂停图标，没歌时禁掉上一首/下一首。
#[cfg(target_os = "windows")]
#[tauri::command]
fn taskbar_sync(app: tauri::AppHandle, playing: bool, has_track: bool) {
    use tauri::Manager;
    use tauri_plugin_thumbar::{ButtonUpdate, ThumbarExt};
    let Some(win) = app.get_webview_window("main") else { return };
    let bar = app.thumbar();
    let (icon, tip) = if playing {
        ("icons/thumbar/pause.ico", "暂停")
    } else {
        ("icons/thumbar/play.ico", "播放")
    };
    if let Err(e) = bar.update(&win, ButtonUpdate::new(2).icon(icon).tooltip(tip)) {
        eprintln!("thumbar update(2): {e}");
    }
    let _ = bar.update(&win, ButtonUpdate::new(1).enabled(has_track));
    let _ = bar.update(&win, ButtonUpdate::new(3).enabled(has_track));
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
fn taskbar_sync(_playing: bool, _has_track: bool) {}

/// Single entry point for the UI; see `lx_service::Service::call` for commands.
#[tauri::command]
async fn call(cmd: String, args: Option<Value>, svc: tauri::State<'_, Arc<Service>>) -> Result<Value, String> {
    svc.call(&cmd, args.unwrap_or(Value::Null)).await.map_err(|e| format!("{e:#}"))
}

/// Opens an http(s) link in the system browser. Tauri denies `target="_blank"`
/// navigations by default, so links like a source's homepage go through here.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    let url = tauri::Url::parse(url.trim()).map_err(|e| format!("无效的链接：{e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("只能打开 http(s) 链接".into());
    }
    let url = url.as_str();
    // Each opener gets the URL as a single argv entry; no shell parses it.
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(url).spawn().map(drop).map_err(|e| format!("无法打开浏览器：{e}"))
}

/// 导出用户数据（设置/歌单/最近播放/音源）到 JSON 文件。对话框阻塞在
/// spawn_blocking 里，不占异步运行时。
///
/// `keys`：只导出这些 store 键（分项导出）；不传 = 全量。
/// `with_sources`：是否带上自定义音源脚本。
#[tauri::command]
async fn export_data(
    svc: tauri::State<'_, Arc<Service>>,
    keys: Option<Vec<String>>,
    with_sources: Option<bool>,
) -> Result<String, String> {
    let keys_ref = keys.as_deref();
    let payload = svc
        .export_payload(keys_ref, with_sources.unwrap_or(true))
        .map_err(|e| format!("{e:#}"))?;
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| format!("序列化失败：{e}"))?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let path = rfd::FileDialog::new()
            .set_title("导出用户数据")
            .add_filter("XM 备份 (json)", &["json"])
            .set_file_name("xm-backup.json")
            .save_file();
        match path {
            Some(p) => std::fs::write(&p, &bytes)
                .map(|_| p.to_string_lossy().into_owned())
                .map_err(|e| format!("写入失败：{e}")),
            None => Err("已取消".to_string()),
        }
    })
    .await
    .map_err(|e| format!("任务失败：{e}"))?;
    res
}

/// 从备份 JSON 恢复用户数据：设置/歌单/音源（音源按内容去重，已存在的跳过）。
/// `keys` / `with_sources` 同 [`export_data`]：只写回勾选的项，其余键保持不动。
#[tauri::command]
async fn import_data(
    svc: tauri::State<'_, Arc<Service>>,
    keys: Option<Vec<String>>,
    with_sources: Option<bool>,
) -> Result<Value, String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("导入用户数据")
            .add_filter("XM 备份 (json)", &["json"])
            .pick_file()
    })
    .await
    .map_err(|e| format!("任务失败：{e}"))?;
    let Some(path) = picked else {
        return Err("已取消".into());
    };
    let raw = std::fs::read(&path).map_err(|e| format!("读取失败：{e}"))?;
    let payload: Value = serde_json::from_slice(&raw).map_err(|e| format!("不是有效的备份 JSON：{e}"))?;
    let keys_ref = keys.as_deref();
    svc.import_payload(&payload, keys_ref, with_sources.unwrap_or(true))
        .await
        .map_err(|e| format!("{e:#}"))
}

/// 弹系统保存框写一段字节（歌单导出 .lxmc 等），返回真实落盘路径；取消返回 null。
#[tauri::command]
async fn save_bytes(
    name: String,
    bytes: Vec<u8>,
    filter_name: String,
    filter_ext: String,
) -> Result<Option<String>, String> {
    let res = tauri::async_runtime::spawn_blocking(move || {
        let ext = filter_ext.clone();
        let path = rfd::FileDialog::new()
            .set_title("保存文件")
            .add_filter(&filter_name, &[ext.as_str()])
            .set_file_name(&name)
            .save_file();
        match path {
            Some(p) => std::fs::write(&p, &bytes)
                .map(|_| Some(p.to_string_lossy().into_owned()))
                .map_err(|e| format!("写入失败：{e}")),
            None => Ok(None),
        }
    })
    .await
    .map_err(|e| format!("任务失败：{e}"))?;
    res
}

/// 选一个文件夹（本地音乐页的「添加文件夹」）。取消返回 null。
#[tauri::command]
async fn pick_folder(svc: tauri::State<'_, Arc<Service>>) -> Result<Option<String>, String> {
    let start = svc.call("localDirs", serde_json::Value::Null).await.ok()
        .and_then(|v| v.get("music").and_then(|x| x.as_str()).map(|s| s.to_string()));
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut d = rfd::FileDialog::new().set_title("选择音乐文件夹");
        if let Some(p) = start.filter(|p| std::path::Path::new(p).is_dir()) {
            d = d.set_directory(p);
        }
        d.pick_folder()
    })
    .await
    .map_err(|e| format!("任务失败：{e}"))?;
    Ok(picked.map(|p| p.to_string_lossy().into_owned()))
}

/// 选一张图片（设置页「应用背景 → 图片」）。取消返回 null。
#[tauri::command]
async fn pick_image() -> Result<Option<String>, String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("选择背景图片")
            .add_filter("图片", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
            .pick_file()
    })
    .await
    .map_err(|e| format!("任务失败：{e}"))?;
    Ok(picked.map(|p| p.to_string_lossy().into_owned()))
}

/// 打开桌面歌词悬浮窗（透明、置顶、不进任务栏）。已存在则显示。
#[tauri::command]
async fn lyrics_window_open(
    app: tauri::AppHandle,
    svc: tauri::State<'_, Arc<Service>>,
    geom: Option<serde_json::Value>,
) -> Result<(), String> {
    // 把 State 里的 Arc 克隆成 owned 再往下走：托盘里那几个后台任务要在 spawn 里开窗，
    // 借 State 会跨 await 变成自引用，编译不过。
    open_lyrics_window(app, svc.inner().clone(), geom).await
}

/// 真正的开窗实现。svc 用 owned `Arc<Service>`，方便后台任务（托盘「仅桌面歌词」）复用。
async fn open_lyrics_window(
    app: tauri::AppHandle,
    svc: Arc<Service>,
    geom: Option<serde_json::Value>,
) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        let _ = w.show();
        return Ok(());
    }
    // 位置/尺寸优先用主窗口传来的记忆值（前端 store 读写已验证可靠；
    // Rust 侧 store 写入会被静默丢弃，之前的位置记忆失效就是它）
    let g = geom.unwrap_or(serde_json::Value::Null);
    let num = |k: &str| g.get(k).and_then(|v| v.as_f64());
    let mut pos: Option<(f64, f64)> = match (num("x"), num("y")) {
        (Some(x), Some(y)) => Some((x, y)),
        _ => None,
    };
    if pos.is_none() {
        if let Some(v) = store_get_quick(&svc, "lyricsWindow").await {
            if let (Some(x), Some(y)) = (
                v.get("x").and_then(|v| v.as_f64()),
                v.get("y").and_then(|v| v.as_f64()),
            ) {
                pos = Some((x, y));
            }
        }
    }
    let mut width = num("width").unwrap_or(720.0);
    let mut font_size = 24.0f64;
    if let Some(v) = store_get_quick(&svc, "settings").await {
        if num("width").is_none() {
            width = v.get("dlWidth").and_then(|x| x.as_f64()).unwrap_or(720.0);
        }
        font_size = v.get("dlFontSize").and_then(|x| x.as_f64()).unwrap_or(24.0);
    }
    // 默认高度按两行字号估；有记忆值就用记忆值（用户拖过的大小）
    let height = num("height").unwrap_or(60.0 + font_size * 1.5 * 2.0 + 16.0);
    let mut builder = tauri::WebviewWindowBuilder::new(
        &app,
        "lyrics",
        tauri::WebviewUrl::App("index.html#/lyrics-float".into()),
    )
    .title("桌面歌词")
    .transparent(true)
    .decorations(false)
    // 普通窗口 z 序：不抢前台、不遮挡正在用的应用（要贴壁纸用「钉在桌面层」）
    .always_on_top(false)
    .skip_taskbar(true)
    // 自由缩放：拖边缘调大小（与锁定穿透互斥；拖主体走 startDragging）
    .resizable(true)
    .min_inner_size(400.0, 80.0)
    // 高度上限放宽：多行显示随高度自适应（6 行大字号也放得下）
    .max_inner_size(1100.0, 520.0)
    .shadow(false)
    // 必须与主窗口（tauri.conf.json 的 additionalBrowserArgs）逐字一致，见 BROWSER_ARGS
    .additional_browser_args(BROWSER_ARGS)
    .inner_size(width, height);
    // 记下来的位置可能落在别的显示器、或者早就拔掉的屏幕上：建到屏幕外＝看不见。
    // 落在所有显示器之外就不要这个位置，交给系统默认摆放。
    if let Some((x, y)) = pos.filter(|(x, y)| point_on_screen(&app, *x, *y)) {
        builder = builder.position(x, y);
    }
    let win = builder.build().map_err(|e| format!("创建桌面歌词窗口失败：{e}"))?;
    // 显式亮出来：builder 默认可见，但窗口一建出来就被别的逻辑 hide 过的话，
    // 这里补一次，别让「建好了却看不见」再出现。
    let _ = win.show();
    Ok(())
}

/// 带超时的 storeGet：歌词窗开窗路径不能被一次慢查询拖死。
async fn store_get_quick(svc: &Arc<Service>, key: &str) -> Option<serde_json::Value> {
    match tokio::time::timeout(
        std::time::Duration::from_millis(600),
        svc.call("storeGet", serde_json::json!({ "key": key })),
    )
    .await
    {
        Ok(Ok(v)) => Some(v),
        _ => None,
    }
}

/// 这个点是否落在某块显示器上（留一点余量，贴边也算）。
fn point_on_screen(app: &tauri::AppHandle, x: f64, y: f64) -> bool {
    let Ok(monitors) = app.available_monitors() else {
        return true;
    };
    if monitors.is_empty() {
        return true;
    }
    monitors.iter().any(|m| {
        let p = m.position();
        let s = m.size();
        let (mx, my) = (p.x as f64, p.y as f64);
        let (mw, mh) = (s.width as f64, s.height as f64);
        x + 60.0 > mx && y + 30.0 > my && x < mx + mw && y < my + mh
    })
}

/// 关闭桌面歌词窗口（销毁，归还内存）。
#[tauri::command]
fn lyrics_window_close(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        w.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 锁定/解锁点击穿透：锁定后鼠标事件直接穿到下层窗口，歌词不被误点。
#[tauri::command]
fn lyrics_window_lock(app: tauri::AppHandle, lock: bool) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        w.set_ignore_cursor_events(lock).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 拖动结束后的位置记忆（歌词窗口在 onMoved 里调用）。
#[tauri::command]
fn lyrics_window_save_pos(app: tauri::AppHandle, svc: tauri::State<'_, Arc<Service>>) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        if let Ok(pos) = w.outer_position() {
            let _ = svc.call(
                "storeSet",
                serde_json::json!({ "key": "lyricsWindow", "value": { "x": pos.x, "y": pos.y } }),
            );
        }
    }
    Ok(())
}

/// 样式变化时同步窗口宽度（高度留给用户自由拖拽，行数随高度自适应）。
#[tauri::command]
fn lyrics_window_resize(app: tauri::AppHandle, width: f64) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        let scale = w.scale_factor().unwrap_or(1.0);
        let h = w.inner_size().map(|s| s.height as f64 / scale).unwrap_or(130.0);
        let _ = w.set_size(tauri::LogicalSize::new(width.max(400.0).min(1100.0), h.max(80.0)));
    }
    Ok(())
}

/// 暂停隐藏联动：显示/隐藏歌词窗（窗口已销毁时静默）。
#[tauri::command]
fn lyrics_window_show(app: tauri::AppHandle, visible: bool) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        if visible {
            let _ = w.show();
        } else {
            let _ = w.hide();
        }
    }
    Ok(())
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| lx_core::urlencoding::decode(v).map(|s| s.into_owned()).ok()).flatten()
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // 单实例必须第一个注册（官方要求：早于其它插件），否则第二个实例可能在
        // 拿到锁之前就跑去初始化别的插件了。
        // 行为：已经有进程时，直接 show + unminimize + set_focus 把旧窗口拉起来。
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // 第二次从快捷方式启动会走到这里。回调不在主线程，而建窗口只能主线程做，
            // 所以整段丢回 run_on_main_thread（轻量模式里窗口是没的，见 show_main）
            let h = app.clone();
            let _ = app.run_on_main_thread(move || show_main(&h));
            // 有些机器上第一次 restore 会被 Windows 的前台锁定吃掉（窗口只在任务栏闪一下，
            // 表现就是「点了快捷方式，主窗口没出来，只有任务栏」）。600ms 后补一次，
            // 这一次窗口已经存在、状态也还原过了，通常就顶上来了。
            let h2 = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(600));
                let hh = h2.clone();
                let _ = h2.run_on_main_thread(move || show_main(&hh));
            });
        }))
        .plugin(thumbar_init())
        // lximg://localhost/?u=<cover url>[&s=<source>&px=<size>]  — covers through the Rust cache, with CORS so
        // the UI can sample colours from them.
        .register_asynchronous_uri_scheme_protocol("lxaudio", |ctx, request, responder| {
            let svc = ctx.app_handle().state::<Arc<Service>>().inner().clone();
            let q = request.uri().query().unwrap_or_default().to_string();
            let key = query_param(&q, "k").unwrap_or_default();
            let range = request.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
            let head = request.method() == tauri::http::Method::HEAD;
            tauri::async_runtime::spawn(async move {
                let resp = match svc.audio_http(&key, range.as_deref(), head).await {
                    Ok(body) => {
                        let cl = if head { body.end.saturating_sub(body.start).saturating_add(1) } else { body.bytes.len() as u64 };
                        let mut b = Response::builder()
                            .status(StatusCode::from_u16(body.status).unwrap_or(StatusCode::OK))
                            .header(header::CONTENT_TYPE, body.mime.as_str())
                            .header(header::ACCEPT_RANGES, "bytes")
                            .header(header::CONTENT_LENGTH, cl)
                            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                            .header(header::CACHE_CONTROL, "private, max-age=31536000");
                        if body.status == 206 {
                            b = b.header(
                                header::CONTENT_RANGE,
                                format!("bytes {}-{}/{}", body.start, body.end, body.total),
                            );
                        }
                        b.body(body.bytes)
                    }
                    Err(_) => Response::builder()
                        .status(StatusCode::NOT_FOUND)
                        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .body(Vec::new()),
                };
                responder.respond(resp.unwrap_or_else(|_| Response::builder().status(StatusCode::INTERNAL_SERVER_ERROR).body(Vec::new()).expect("resp")));
            });
        })
        // lxfile://localhost/?p=<绝对路径>  — 本地音乐页的音频，走和缓存同一套 Range 逻辑
        .register_asynchronous_uri_scheme_protocol("lxfile", |ctx, request, responder| {
            let svc = ctx.app_handle().state::<Arc<Service>>().inner().clone();
            let q = request.uri().query().unwrap_or_default().to_string();
            let path = query_param(&q, "p").unwrap_or_default();
            let range = request.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
            let head = request.method() == tauri::http::Method::HEAD;
            tauri::async_runtime::spawn(async move {
                let resp = match svc.file_http(&path, range.as_deref(), head).await {
                    Ok(body) => {
                        let cl = if head { body.end.saturating_sub(body.start).saturating_add(1) } else { body.bytes.len() as u64 };
                        let mut b = Response::builder()
                            .status(StatusCode::from_u16(body.status).unwrap_or(StatusCode::OK))
                            .header(header::CONTENT_TYPE, body.mime.as_str())
                            .header(header::ACCEPT_RANGES, "bytes")
                            .header(header::CONTENT_LENGTH, cl)
                            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
                        if body.status == 206 {
                            b = b.header(
                                header::CONTENT_RANGE,
                                format!("bytes {}-{}/{}", body.start, body.end, body.total),
                            );
                        }
                        b.body(body.bytes)
                    }
                    Err(e) => Response::builder()
                        .status(StatusCode::NOT_FOUND)
                        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .body(e.to_string().into_bytes()),
                };
                responder.respond(resp.unwrap_or_else(|_| Response::builder().status(StatusCode::INTERNAL_SERVER_ERROR).body(Vec::new()).expect("resp")));
            });
        })
        .register_asynchronous_uri_scheme_protocol("lximg", |ctx, request, responder| {
            let svc = ctx.app_handle().state::<Arc<Service>>().inner().clone();
            let q = request.uri().query().unwrap_or_default().to_string();
            let url = query_param(&q, "u").unwrap_or_default();
            let source = query_param(&q, "s");
            let px = query_param(&q, "px").and_then(|p| p.parse::<u32>().ok());
            tauri::async_runtime::spawn(async move {
                let resp = match svc.image_sized(&url, source.as_deref(), px).await {
                    Ok((bytes, ct)) => Response::builder()
                        .header(header::CONTENT_TYPE, ct)
                        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .header(header::CACHE_CONTROL, "max-age=604800")
                        .body(bytes),
                    Err(e) => Response::builder()
                        .status(StatusCode::BAD_GATEWAY)
                        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .body(e.to_string().into_bytes()),
                };
                responder.respond(resp.expect("response"));
            });
        })
        .setup(|app| {
            init_taskbar(app.handle());
            let dir = app.path().app_data_dir()?;
            // 轻量模式的音频目录也从这里派生，所以先 clone 一份再交给 Service
            let lite_dir = dir.join("lite-audio");
            let svc = Arc::new(Service::new(dir)?);
            svc.init_self();
            if let Err(e) = svc.start_audio_loopback() {
                eprintln!("audio loopback: {e:#}");
            }
            app.manage(audio::Lite::new(svc.clone(), lite_dir));
            app.manage(svc.clone());
            app.manage(AppFlags { quitting: AtomicBool::new(false), lite: AtomicBool::new(false), lyrics_only: AtomicBool::new(false) });
            tauri::async_runtime::spawn(async move { svc.restore().await });

            app.manage(TrayStore::default());
            spawn_lite_watchdog(app.handle().clone());
            spawn_lyrics_only_pump(app.handle().clone());
            // 冷启动兜底：主窗口是 visible:false，正常由前端等首帧配色落定再 show
            // （避免「白一下 → 变深色」连闪）。但那个 show 挂在 loadSettings/loadLibrary
            // 之后，一旦后端初始化慢或者某个 promise 不落地，窗口就永远隐身 —— 表现就是
            // 只有任务栏一个图标，点了才出来。3 秒还没露脸就直接 show，宁可闪一下。
            {
                let h = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    let hh = h.clone();
                    let _ = h.run_on_main_thread(move || {
                        // 启动后 3 秒这个窗口还没露脸（隐藏或最小化在任务栏），
                        // 直接拉前台。只跑这一次，不影响用户之后主动最小化。
                        if let Some(w) = hh.get_webview_window("main") {
                            let hidden = !w.is_visible().unwrap_or(true);
                            let minned = w.is_minimized().unwrap_or(false);
                            if hidden || minned {
                                restore_main(&w);
                                refresh_tray_menu(&hh);
                            }
                        }
                    });
                });
            }
            let menu = tray_menu(app.handle(), &[] as &[(String, String)])?;
            let mut tray = TrayIconBuilder::with_id("menu-bar")
                .menu(&menu)
                .tooltip("XM")
                // 左键直接显示主窗口，右键才弹菜单（常规软件行为）
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        // 轻量模式里窗口是销毁状态，show_main 唤不回来，得重建
                        if let Err(e) = ensure_main(&tray.app_handle()) {
                            eprintln!("tray open: {e}");
                        }
                    }
                })
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        // 轻量模式下窗口已经销毁，这时要把 webview 建回来
                        if let Err(e) = ensure_main(app) {
                            eprintln!("open window: {e}");
                        }
                    }
                    "play" => {
                        if has_main(app) {
                            let _ = app.emit("tray", "play-pause");
                        } else {
                            app.state::<audio::Lite>().send(audio::Cmd::Toggle);
                        }
                    }
                    "next" => {
                        if has_main(app) {
                            let _ = app.emit("tray", "next");
                        } else {
                            app.state::<audio::Lite>().send(audio::Cmd::Next);
                        }
                    }
                    "prev" => {
                        if has_main(app) {
                            let _ = app.emit("tray", "prev");
                        } else {
                            app.state::<audio::Lite>().send(audio::Cmd::Prev);
                        }
                    }
                    // 轻量模式开关：勾上时窗口还活着 → 先让前端交接队列再销毁窗口；
                    // 已在轻量里 → 重建窗口回来。
                    "lite" => {
                        let f = app.state::<AppFlags>();
                        let pure = f.lite.load(Ordering::Relaxed) && !f.lyrics_only.load(Ordering::Relaxed);
                        if pure {
                            // 已经在纯轻量里，再点一次 = 退出
                            if let Err(e) = ensure_main(app) {
                                eprintln!("lite exit: {e}");
                            }
                        } else if has_main(app) {
                            // 前端收到后做 handOffToLite + liteEnter（它自己 destroy 窗口），
                            // Rust 只负责说一声，避免把前端正在播的队列丢掉。
                            // auto:false = 手动，桌面歌词一起收。
                            let _ = app.emit("tray-lite", serde_json::json!({ "auto": false }));
                        } else {
                            // 从「仅桌面歌词」切到纯轻量：把歌词窗也拆掉
                            let h = app.clone();
                            let _ = h.clone().run_on_main_thread(move || {
                                if let Some(w) = h.get_webview_window("lyrics") {
                                    if let Err(e) = w.destroy() {
                                        eprintln!("lite destroy lyrics: {e}");
                                    }
                                }
                                let f = h.state::<AppFlags>();
                                f.lite.store(true, Ordering::Relaxed);
                                f.lyrics_only.store(false, Ordering::Relaxed);
                                refresh_tray_menu(&h);
                            });
                        }
                        refresh_tray_menu(app);
                    }
                    // 「仅桌面歌词」：主窗口还在时交给前端交接队列（和设置页同一入口）；
                    // 已经在轻量态时只把桌面歌词窗开出来，主窗口不重建。
                    "lyrics-only" => {
                        let in_lo = app.state::<AppFlags>().lyrics_only.load(Ordering::Relaxed);
                        if in_lo {
                            // 已经在这层，再点一次 = 退出（主窗口建回来）
                            if let Err(e) = ensure_main(app) {
                                eprintln!("lyrics-only exit: {e}");
                            }
                            refresh_tray_menu(app);
                        } else if has_main(app) {
                            let _ = app.emit("tray-lyrics-only", true);
                        } else {
                            let h = app.clone();
                            tauri::async_runtime::spawn(async move {
                                // 先克隆出 owned Arc（这一行不跨 await，借用立刻结束）
                                let svc = h.state::<Arc<Service>>().inner().clone();
                                if let Err(e) = open_lyrics_window(h.clone(), svc, None).await {
                                    eprintln!("lyrics-only open: {e}");
                                }
                                let f = h.state::<AppFlags>();
                                f.lite.store(true, Ordering::Relaxed);
                                f.lyrics_only.store(true, Ordering::Relaxed);
                                refresh_tray_menu(&h);
                            });
                        }
                    }
                    "quit" => {
                        app.state::<AppFlags>().quitting.store(true, Ordering::Relaxed);
                        app.exit(0);
                    }
                    // 点某个歌单：交给前端开播，不碰窗口（轻量模式就靠这条）
                    other if other.starts_with("pl:") => {
                        let id = &other[3..];
                        if !id.is_empty() && id != "none" {
                            if has_main(app) {
                                let _ = app.emit("tray-playlist", id.to_string());
                            } else {
                                // 轻量模式：歌单内容前端早就推过来了，这里直接开播
                                let store = app.state::<TrayStore>();
                                let songs = store.songs_of(id);
                                if !songs.is_empty() {
                                    app.state::<audio::Lite>()
                                        .send(audio::Cmd::Play(songs, 0, store.quality(), store.volume(), false));
                                }
                            }
                        }
                    }
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<AppFlags>().quitting.load(Ordering::Relaxed) {
                    return;
                }
                api.prevent_close();
                // Windows：最小化到任务栏而不是隐藏 —— 隐藏后任务栏按钮会消失，
                // 再点任务栏图标（含固定的启动图标）不会拉起窗口，只剩托盘一条路。
                // 最小化保留任务栏按钮，左键单击即可还原，符合系统习惯。
                #[cfg(target_os = "windows")]
                {
                    let _ = window.minimize();
                }
                #[cfg(not(target_os = "windows"))]
                hide_to_menu_bar(&window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            call,
            open_url,
            export_data,
            import_data,
            save_bytes,
            pick_folder,
            pick_image,
            lyrics_window_open,
            lyrics_window_close,
            lyrics_window_lock,
            lyrics_window_save_pos,
            lyrics_window_resize,
            lyrics_window_show,
            taskbar_sync,
            tray_playlists,
            lite_play,
            lite_volume,
            lite_toggle,
            lite_next,
            lite_prev,
            lite_seek,
            lite_stop,
            lite_status,
            lite_auto_minutes,
            lite_queue,
            lite_enter,
            lite_exit,
            lyrics_only_enter
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // 轻量模式把唯一的主窗口 destroy 掉，Tauri 会当成「没窗口了」直接退进程
            // —— 这就是之前轻量一开、连托盘和声音一起没的原因。托盘图标还在就拦下来，
            // 只有显式「退出 XM」（quitting=true）或者 app.exit 才真的退。
            if let tauri::RunEvent::ExitRequested { api, .. } = _event {
                if !_app.state::<AppFlags>().quitting.load(Ordering::Relaxed) {
                    api.prevent_exit();
                }
            }
            // Clicking the Dock icon brings the hidden window back (macOS only;
            // elsewhere the tray icon's left-click does).
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main(_app);
            }
        });
}
