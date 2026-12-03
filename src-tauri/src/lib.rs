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
        .invoke_handler(tauri::generate_handler![call, open_url])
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
