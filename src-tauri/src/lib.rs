use lx_service::Service;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::http::{header, Response, StatusCode};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager};

struct AppFlags {
    quitting: AtomicBool,
}

fn show_main(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
        let _ = app.set_dock_visibility(true);
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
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
#[tauri::command]
async fn export_data(svc: tauri::State<'_, Arc<Service>>) -> Result<String, String> {
    let payload = svc.export_payload().map_err(|e| format!("{e:#}"))?;
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| format!("序列化失败：{e}"))?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let path = rfd::FileDialog::new()
            .set_title("导出用户数据")
            .add_filter("LX-AM 备份 (json)", &["json"])
            .set_file_name("lx-am-backup.json")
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
#[tauri::command]
async fn import_data(svc: tauri::State<'_, Arc<Service>>) -> Result<Value, String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("导入用户数据")
            .add_filter("LX-AM 备份 (json)", &["json"])
            .pick_file()
    })
    .await
    .map_err(|e| format!("任务失败：{e}"))?;
    let Some(path) = picked else {
        return Err("已取消".into());
    };
    let raw = std::fs::read(&path).map_err(|e| format!("读取失败：{e}"))?;
    let payload: Value = serde_json::from_slice(&raw).map_err(|e| format!("不是有效的备份 JSON：{e}"))?;
    svc.import_payload(&payload).await.map_err(|e| format!("{e:#}"))
}

/// 打开桌面歌词悬浮窗（透明、置顶、不进任务栏）。已存在则显示。
#[tauri::command]
async fn lyrics_window_open(app: tauri::AppHandle, svc: tauri::State<'_, Arc<Service>>) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("lyrics") {
        let _ = w.show();
        return Ok(());
    }
    // 上次拖动后记忆的位置（lyricsWindow 键）+ 设置里的宽高（settings 键）
    let mut pos: Option<(f64, f64)> = None;
    if let Ok(v) = svc.call("storeGet", serde_json::json!({ "key": "lyricsWindow" })).await {
        if let (Some(x), Some(y)) = (
            v.get("x").and_then(|v| v.as_f64()),
            v.get("y").and_then(|v| v.as_f64()),
        ) {
            pos = Some((x, y));
        }
    }
    let mut width = 720.0f64;
    let mut font_size = 24.0f64;
    if let Ok(v) = svc.call("storeGet", serde_json::json!({ "key": "settings" })).await {
        width = v.get("dlWidth").and_then(|x| x.as_f64()).unwrap_or(720.0);
        font_size = v.get("dlFontSize").and_then(|x| x.as_f64()).unwrap_or(24.0);
    }
    // 默认高度按两行字号估；用户可自由拖拽缩放，行数随高度自适应
    let height = 60.0 + font_size * 1.5 * 2.0 + 16.0;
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
    .max_inner_size(1100.0, 220.0)
    .shadow(false)
    .inner_size(width, height);
    if let Some((x, y)) = pos {
        builder = builder.position(x, y);
    }
    builder.build().map_err(|e| format!("创建桌面歌词窗口失败：{e}"))?;
    Ok(())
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

/// 钉在桌面层（Windows）：把歌词窗 SetParent 到壁纸层 WorkerW，
/// 效果 = 永远在桌面/图标之上、被一切应用窗口覆盖。关闭恢复普通窗口。
#[tauri::command]
fn lyrics_window_desktop_layer(app: tauri::AppHandle, enable: bool) -> Result<(), String> {
    let Some(w) = app.get_webview_window("lyrics") else {
        return Ok(());
    };
    #[cfg(target_os = "windows")]
    {
        let hwnd = w.hwnd().map_err(|e| format!("取窗口句柄失败：{e}"))?.0;
        desktop_layer::set(hwnd as _, enable).map_err(|e| e)?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enable;
        return Err("桌面层仅支持 Windows".into());
    }
    // 桌图层下窗口由桌面 z 序管理，置顶无意义
    let _ = w.set_always_on_top(false);
    Ok(())
}

#[cfg(target_os = "windows")]
mod desktop_layer {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowExW, FindWindowW, SendMessageTimeoutW, SetParent,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Win11 上 SHELLDLL_DefView 常不在 Progman 直下，而在某个 WorkerW 下；
    /// 正确做法是枚举全部顶层窗口找到含该子窗口的那个，再取 z 序其后
    /// 的第一个 WorkerW。发 0x052C 让 Explorer 生成可挂载的 WorkerW。
    pub fn set(hwnd: HWND, enable: bool) -> Result<(), String> {
        unsafe {
            if enable {
                let progman_class = wide("Progman");
                let progman = FindWindowW(progman_class.as_ptr(), std::ptr::null());
                if progman.is_null() {
                    return Err("找不到 Progman 桌面宿主".into());
                }
                let mut result: usize = 0;
                SendMessageTimeoutW(progman, 0x052C, 0, 0, 0x0002, 1000, &mut result);

                struct Ctx {
                    wrapper: HWND,
                }
                unsafe extern "system" fn enum_proc(top: HWND, lparam: LPARAM) -> BOOL {
                    let ctx = &mut *(lparam as *mut Ctx);
                    let cls = wide("SHELLDLL_DefView");
                    if !FindWindowExW(top, std::ptr::null_mut(), cls.as_ptr(), std::ptr::null()).is_null() {
                        ctx.wrapper = top;
                        return 0; // 找到即停
                    }
                    1
                }
                let mut ctx = Ctx { wrapper: std::ptr::null_mut() };
                EnumWindows(Some(enum_proc), &mut ctx as *mut Ctx as LPARAM);
                if ctx.wrapper.is_null() {
                    return Err("找不到桌面图标层（SHELLDLL_DefView）".into());
                }
                let workerw_class = wide("WorkerW");
                let workerw = FindWindowExW(
                    std::ptr::null_mut(),
                    ctx.wrapper,
                    workerw_class.as_ptr(),
                    std::ptr::null(),
                );
                if workerw.is_null() {
                    return Err("找不到 WorkerW 桌面层".into());
                }
                if SetParent(hwnd, workerw).is_null() {
                    return Err("挂载桌面层失败".into());
                }
            } else {
                if SetParent(hwnd, std::ptr::null_mut()).is_null() {
                    return Err("脱离桌面层失败".into());
                }
            }
        }
        Ok(())
    }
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
            let dir = app.path().app_data_dir()?;
            let svc = Arc::new(Service::new(dir)?);
            svc.init_self();
            if let Err(e) = svc.start_audio_loopback() {
                eprintln!("audio loopback: {e:#}");
            }
            app.manage(svc.clone());
            app.manage(AppFlags { quitting: AtomicBool::new(false) });
            tauri::async_runtime::spawn(async move { svc.restore().await });

            let show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
            let play = MenuItem::with_id(app, "play", "播放 / 暂停", true, None::<&str>)?;
            let next = MenuItem::with_id(app, "next", "下一首", true, None::<&str>)?;
            let prev = MenuItem::with_id(app, "prev", "上一首", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出洛雪音乐", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&show, &sep, &play, &next, &prev, &sep, &quit])?;
            let mut tray = TrayIconBuilder::with_id("menu-bar")
                .menu(&menu)
                .tooltip("洛雪音乐 AM")
                .show_menu_on_left_click(true)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show_main(app),
                    "play" => {
                        let _ = app.emit("tray", "play-pause");
                    }
                    "next" => {
                        let _ = app.emit("tray", "next");
                    }
                    "prev" => {
                        let _ = app.emit("tray", "prev");
                    }
                    "quit" => {
                        app.state::<AppFlags>().quitting.store(true, Ordering::Relaxed);
                        app.exit(0);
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
                hide_to_menu_bar(&window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            call,
            open_url,
            export_data,
            import_data,
            lyrics_window_open,
            lyrics_window_close,
            lyrics_window_lock,
            lyrics_window_save_pos,
            lyrics_window_resize,
            lyrics_window_show,
            lyrics_window_desktop_layer
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // Clicking the Dock icon brings the hidden window back (macOS only;
            // elsewhere the tray menu's "显示主窗口" does).
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main(_app);
            }
        });
}
