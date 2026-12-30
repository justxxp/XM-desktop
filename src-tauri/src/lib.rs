use lx_service::Service;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::http::{header, Response, StatusCode};
use tauri::menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};

/// 主窗口在 tauri.conf.json 里挂的 additionalBrowserArgs。
/// WebView2 的 Environment 是「按 user data 目录单例」的，参数只在第一个窗口创建时生效，
/// 之后再用不同的参数去建第二个 webview 会直接失败：HRESULT 0x8007139F（ERROR_INVALID_STATE）。
/// 所以桌面歌词窗口必须传一模一样的字符串（顺序也不能变），否则歌词窗口建不出来。
const BROWSER_ARGS: &str = "--disable-background-timer-throttling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding";

struct AppFlags {
    /// 有没有点过「退出 XM」：只有显式退出才真的结束进程，
    /// 平时点关闭按钮是收进任务栏。
    quitting: AtomicBool,
}

/// 前端推过来的一个歌单：菜单只用到 id/name。
#[derive(serde::Deserialize)]
struct TrayEntry {
    id: String,
    name: String,
}

/// 托盘「播放列表」子菜单的数据源：前端把歌单清单推过来，菜单据此重建。
struct TrayStore {
    lists: std::sync::Mutex<Vec<(String, String)>>,
    /// 桌面歌词是否已锁定（托盘菜单文字要在「锁定/解锁」之间切）
    dl_locked: std::sync::atomic::AtomicBool,
    /// 桌面歌词窗口是否开着（托盘菜单文字要在「打开/关闭」之间切）
    dl_open: std::sync::atomic::AtomicBool,
}

impl Default for TrayStore {
    fn default() -> Self {
        Self { lists: Default::default(), dl_locked: Default::default(), dl_open: Default::default() }
    }
}

/// 桌面歌词锁定后的「局部穿透」状态。
/// 系统只支持整窗穿透，所以自己轮询光标：落在可交互矩形里才恢复点击，其余保持穿透。
#[derive(Default)]
struct LyricsHit {
    locked: std::sync::atomic::AtomicBool,
    /// 可交互矩形（逻辑像素，相对窗口左上角，顺序 x/y/w/h），由前端上报
    rects: std::sync::Mutex<Vec<[f64; 4]>>,
    /// 窗口在屏幕上的物理位置与尺寸 + 缩放比，前端 onMoved/onResized 时上报
    geom: std::sync::Mutex<Option<(i32, i32, i32, i32, f64)>>,
}

impl TrayStore {
    fn lists(&self) -> Vec<(String, String)> {
        self.lists.lock().map(|v| v.clone()).unwrap_or_default()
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

    let quit = MenuItem::with_id(app, "quit", "退出 XM", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let sep3 = PredefinedMenuItem::separator(app)?;

    // 桌面歌词：单独一档，和「播放列表」用分割线隔开。里面两项都不挂勾、不挂 emoji，
    // 文字随状态切换：点「打开桌面歌词」就变成「关闭桌面歌词」，点「锁定」变「解锁」。
    // 这样两项文字都从菜单最左边同一列起，不会出现「勾/锁起点错一格」的对齐问题。
    {
        use tauri::Manager as _;
        let st = app.state::<TrayStore>();
        let locked = st.dl_locked.load(Ordering::Relaxed);
        let shown = st.dl_open.load(Ordering::Relaxed);
        let toggle_text = if shown { "关闭桌面歌词" } else { "打开桌面歌词" };
        let lock_text = if locked { "解锁桌面歌词" } else { "锁定桌面歌词" };
        let dl_toggle = MenuItem::with_id(app, "dl:toggle", toggle_text, true, None::<&str>)?;
        // 桌面歌词没开时这一项没意义，置灰
        let dl_lock = MenuItem::with_id(app, "dl:lock", lock_text, shown, None::<&str>)?;
        let dl_menu = Submenu::with_items(app, "桌面歌词", true, &[&dl_toggle, &dl_lock])?;
        return Menu::with_items(
            app,
            &[&open_item, &sep, &play, &next, &prev, &sep3, &dl_menu, &playlists, &sep2, &quit],
        );
    }
}

fn refresh_tray_menu(app: &tauri::AppHandle) {
    let lists = app.state::<TrayStore>().lists();
    if let Ok(menu) = tray_menu(app, &lists) {
        if let Some(tray) = app.tray_by_id("menu-bar") {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

/// 前端推歌单清单（含歌曲内容）：托盘子菜单要用它列歌单、带着歌单开播。
#[tauri::command]
fn tray_playlists(app: tauri::AppHandle, items: Vec<TrayEntry>) -> Result<(), String> {
    let store = app.state::<TrayStore>();
    let lists: Vec<(String, String)> = items.into_iter().map(|it| (it.id, it.name)).collect();
    *store.lists.lock().unwrap() = lists;
    refresh_tray_menu(&app);
    Ok(())
}

/// 主窗口是否还在。
fn has_main(app: &tauri::AppHandle) -> bool {
    app.get_webview_window("main").is_some()
}

/// 把主窗口弄出来：还在就前置，不在了按配置重建（托盘「显示 XM」走这条路）。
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
    Ok(())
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
    // 窗口被 destroy 过的话 get_webview_window 拿不到东西，这里兜底重建一个。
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

/// 主窗口标题跟随当前歌曲：「歌名 - 歌手」，没歌时回到应用名。
/// 影响的是任务栏悬停提示、Alt+Tab，以及那些读窗口标题的第三方工具
/// （灵动岛、直播挂件之类）。Windows 的系统媒体面板不吃这一套，它只认 SMTC 会话。
#[tauri::command]
fn set_now_playing_title(app: tauri::AppHandle, title: Option<String>) {
    /// tauri.conf.json 里 main 窗口的初始标题
    const APP_TITLE: &str = "XM";
    /// 太长会在任务栏提示里被系统截断，自己先收一下
    const MAX_CHARS: usize = 60;
    let text = match title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        Some(t) => {
            let mut s: String = t.chars().take(MAX_CHARS).collect();
            if t.chars().count() > MAX_CHARS {
                s.push('…');
            }
            s
        }
        None => APP_TITLE.to_string(),
    };
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_title(&text);
    }
}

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

/// 真正的开窗实现。svc 用 owned `Arc<Service>`，方便后台任务复用。
async fn open_lyrics_window(
    app: tauri::AppHandle,
    svc: Arc<Service>,
    geom: Option<serde_json::Value>,
) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        // 已存在就直接亮出来。之前只 show()，窗口刚好在被销毁（用户点过 ✕）时
        // show 会失败但错误被吞掉 —— 表现就是「点打开没反应、桌面歌词再也打不开」。
        let _ = w.unminimize();
        if w.show().is_ok() && w.is_visible().unwrap_or(false) {
            mark_dl_open(&app, true);
            return Ok(());
        }
        // 还在销毁流程里：等它彻底关掉再往下重建
        let _ = w.close();
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        if app.get_webview_window("lyrics").is_some() {
            return Err("桌面歌词窗口正在关闭，稍后再点一次".to_string());
        }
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
    // 最小宽度只要放得下右侧的锁 + ✕ 和至少一列控件。左边那排（字号/字重/颜色/对齐/
    // 行距/透明度/译罗）窄了会自己换行，所以宽度可以压到 380 还不重叠。
    .min_inner_size(380.0, 96.0)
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
    // 建完再补一次：WebView2 首帧慢的时候，前面那次 show 有可能落在窗口还没准备好之前，
    // 用户看到的就是「闪一下就没了」。400ms 后再确认一遍可见。
    {
        let w = win.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            if !w.is_visible().unwrap_or(true) {
                let _ = w.show();
            }
        });
    }
    mark_dl_open(&app, true);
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
    mark_dl_open(&app, false);
    Ok(())
}

/// 记住桌面歌词的开/关状态，顺带把托盘菜单文字刷成对应的那一项。
fn mark_dl_open(app: &tauri::AppHandle, open: bool) {
    use tauri::Manager as _;
    app.state::<TrayStore>().dl_open.store(open, Ordering::Relaxed);
    // 锁定是临时态：每次开或关都回到未锁定，否则托盘那句「解锁桌面歌词」会一直挂着，
    // 下次开窗也直接是穿透态（看到的就是「闪一下什么都没有」）
    app.state::<TrayStore>().dl_locked.store(false, Ordering::Relaxed);
    // 主窗口那边的 `settings.desktopLyrics` 是「要不要往浮窗推状态」的开关，
    // 它只在设置页被改过。从托盘开窗没人动它，dl-song / dl-time 就全被挡掉——
    // 表现就是浮窗里「没有正在播放的歌曲」、点歌词行主界面进度跳了但浮窗高亮不动。
    // 所以开/关都广播一次，让前端跟着同步。
    let _ = app.emit("dl-open", open);
    refresh_tray_menu(app);
}

/// 锁定/解锁点击穿透：锁定后鼠标事件直接穿到下层窗口，歌词不被误点。
#[tauri::command]
fn lyrics_window_lock(app: tauri::AppHandle, lock: bool) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        w.set_ignore_cursor_events(lock).map_err(|e| e.to_string())?;
    }
    // 托盘那一项的文字要跟着在「锁定/解锁」之间切
    {
        use tauri::Manager as _;
        app.state::<TrayStore>().dl_locked.store(lock, Ordering::Relaxed);
        app.state::<LyricsHit>().locked.store(lock, Ordering::Relaxed);
    }
    refresh_tray_menu(&app);
    Ok(())
}

/// 前端上报「锁定态下还能点的区域」（逻辑像素，相对窗口左上角）。
#[tauri::command]
fn lyrics_hit_rects(app: tauri::AppHandle, rects: Vec<[f64; 4]>) {
    use tauri::Manager as _;
    if let Ok(mut r) = app.state::<LyricsHit>().rects.lock() {
        *r = rects;
    }
}

/// 前端上报窗口在屏幕上的物理位置/尺寸与缩放比（移动、缩放时推一次）。
#[tauri::command]
fn lyrics_window_geom(app: tauri::AppHandle, x: i32, y: i32, w: i32, h: i32, scale: f64) {
    use tauri::Manager as _;
    if let Ok(mut g) = app.state::<LyricsHit>().geom.lock() {
        *g = Some((x, y, w, h, if scale > 0.1 { scale } else { 1.0 }));
    }
}

/// 每 60ms 看一次光标：锁定状态下只有落在上报的矩形里才允许点击，别处全部穿透。
#[cfg(target_os = "windows")]
fn start_lyrics_hit_test(app: tauri::AppHandle) {
    use tauri::Manager as _;
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    std::thread::spawn(move || {
        let mut captured = false; // 当前是不是「允许点击」状态
        loop {
            std::thread::sleep(std::time::Duration::from_millis(60));
            if app.get_webview_window("lyrics").is_none() {
                captured = false;
                continue;
            }
            let hit = app.state::<LyricsHit>();
            if !hit.locked.load(Ordering::Relaxed) {
                if captured {
                    if let Some(w) = app.get_webview_window("lyrics") {
                        let _ = w.set_ignore_cursor_events(false);
                    }
                    captured = false;
                }
                continue;
            }
            let geom = *hit.geom.lock().unwrap();
            let rects = hit.rects.lock().map(|r| r.clone()).unwrap_or_default();
            let Some((wx, wy, ww, wh, scale)) = geom else { continue };
            let mut pt = POINT { x: 0, y: 0 };
            // SAFETY: GetCursorPos 只写我们给的结构体
            if unsafe { GetCursorPos(&mut pt) } == 0 {
                continue;
            }
            let (px, py) = (pt.x as f64, pt.y as f64);
            let in_win =
                px >= wx as f64 && px < (wx + ww) as f64 && py >= wy as f64 && py < (wy + wh) as f64;
            let over = in_win && {
                let rx = (px - wx as f64) / scale;
                let ry = (py - wy as f64) / scale;
                rects.iter().any(|r| rx >= r[0] && rx <= r[0] + r[2] && ry >= r[1] && ry <= r[1] + r[3])
            };
            if over != captured {
                if let Some(w) = app.get_webview_window("lyrics") {
                    let _ = w.set_ignore_cursor_events(!over);
                }
                captured = over;
            }
        }
    });
}

#[cfg(not(target_os = "windows"))]
fn start_lyrics_hit_test(_app: tauri::AppHandle) {}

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

/// 样式变化时同步窗口尺寸。`height` 不传就保持当前高度（用户自己拖过的大小）。
/// 行数/字号变了由前端算好高度传进来——胶囊 + 歌词区一共这么高，不多留空白。
#[tauri::command]
fn lyrics_window_resize(app: tauri::AppHandle, width: f64, height: Option<f64>) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        let scale = w.scale_factor().unwrap_or(1.0);
        let h = height
            .unwrap_or_else(|| w.inner_size().map(|s| s.height as f64 / scale).unwrap_or(130.0))
            .clamp(80.0, 520.0);
        let _ = w.set_size(tauri::LogicalSize::new(width.max(400.0).min(1100.0), h));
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
            // 所以整段丢回 run_on_main_thread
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
            let svc = Arc::new(Service::new(dir)?);
            svc.init_self();
            if let Err(e) = svc.start_audio_loopback() {
                eprintln!("audio loopback: {e:#}");
            }
            app.manage(svc.clone());
            app.manage(AppFlags { quitting: AtomicBool::new(false) });
            tauri::async_runtime::spawn(async move { svc.restore().await });

            app.manage(TrayStore::default());
            app.manage(LyricsHit::default());
            // 桌面歌词锁定后要「只有那一小块能点、其余穿透」，系统做不到局部，这里自己轮询
            start_lyrics_hit_test(app.handle().clone());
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
                        if let Err(e) = ensure_main(&tray.app_handle()) {
                            eprintln!("tray open: {e}");
                        }
                    }
                })
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        if let Err(e) = ensure_main(app) {
                            eprintln!("open window: {e}");
                        }
                    }
                    // 播放动作一律交给 webview 里的播放器：它才是唯一出声的地方
                    "play" => {
                        let _ = app.emit("tray", "play-pause");
                    }
                    "next" => {
                        let _ = app.emit("tray", "next");
                    }
                    "prev" => {
                        let _ = app.emit("tray", "prev");
                    }
                    // 桌面歌词：一个「打开/关闭」开关项 + 一个「锁定/解锁」开关项
                    "dl:toggle" => {
                        use tauri::Manager as _;
                        let shown = app.state::<TrayStore>().dl_open.load(Ordering::Relaxed);
                        if shown {
                            let _ = lyrics_window_close(app.clone());
                            let st = app.state::<TrayStore>();
                            st.dl_open.store(false, Ordering::Relaxed);
                            st.dl_locked.store(false, Ordering::Relaxed);
                            refresh_tray_menu(app);
                        } else {
                            let h = app.clone();
                            let svc = app.state::<Arc<Service>>().inner().clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(e) = open_lyrics_window(h.clone(), svc, None).await {
                                    eprintln!("tray lyrics open: {e}");
                                }
                                refresh_tray_menu(&h);
                            });
                        }
                    }
                    "dl:lock" => {
                        let next = {
                            let st = app.state::<TrayStore>();
                            let n = !st.dl_locked.load(Ordering::Relaxed);
                            st.dl_locked.store(n, Ordering::Relaxed);
                            n
                        };
                        let _ = lyrics_window_lock(app.clone(), next);
                        // 窗口里的胶囊按钮状态跟着变（锁定后整条胶囊本来就不显示）
                        let _ = app.emit("dl-lock", next);
                        refresh_tray_menu(app);
                    }
                    "quit" => {
                        app.state::<AppFlags>().quitting.store(true, Ordering::Relaxed);
                        app.exit(0);
                    }
                    // 点某个歌单：直接把事件发给界面开播，不碰窗口（静默换歌单）。
                    // 最小化/收进任务栏时 webview 还在跑，声音照常出；只有窗口真被销毁
                    // 过（例如异常退出后重建）才需要先把它建出来。
                    other if other.starts_with("pl:") => {
                        let id = &other[3..];
                        if !id.is_empty() && id != "none" {
                            if !has_main(app) {
                                if let Err(e) = ensure_main(app) {
                                    eprintln!("playlist window: {e}");
                                }
                            }
                            let _ = app.emit("tray-playlist", id.to_string());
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
            lyrics_hit_rects,
            lyrics_window_geom,
            lyrics_window_close,
            lyrics_window_lock,
            lyrics_window_save_pos,
            lyrics_window_resize,
            lyrics_window_show,
            taskbar_sync,
            set_now_playing_title,
            tray_playlists
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // 窗口全关掉时 Tauri 默认直接退进程；托盘图标还在就拦下来，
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
