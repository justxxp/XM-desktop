//! `cargo run -p lx-devbridge -- <data-dir> [port]`
//! POST /call {"cmd": "...", "args": {...}} -> {"ok": true, "data": ...} | {"ok": false, "error": "..."}
//! GET  /img?u=<url>[&s=<source>&px=<size>] -> cached cover bytes
//! Bound to 127.0.0.1 only. Never shipped in the app.

use serde_json::{json, Value};
use std::sync::Arc;
use tiny_http::{Header, Method, Response, Server};

fn cors() -> Vec<Header> {
    vec![
        Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap(),
        Header::from_bytes("Access-Control-Allow-Headers", "content-type").unwrap(),
        Header::from_bytes("Access-Control-Allow-Methods", "GET, POST, OPTIONS").unwrap(),
    ]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| "./devdata".into());
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(1431);
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let svc = Arc::new(lx_service::Service::new(dir.into()).expect("service"));
    svc.init_self();
    rt.block_on(svc.restore());
    let server = Server::http(("127.0.0.1", port)).expect("bind");
    println!("lx-devbridge listening on http://127.0.0.1:{port}");
    for mut req in server.incoming_requests() {
        let svc = svc.clone();
        let handle = rt.handle().clone();
        std::thread::spawn(move || {
            let url = req.url().to_string();
            let mut resp = if *req.method() == Method::Options {
                Response::from_data(Vec::new()).with_status_code(204)
            } else if let Some(q) = url.strip_prefix("/img?") {
                let param = |k: &str| {
                    q.split('&').find_map(|kv| kv.split_once('=').filter(|(a, _)| *a == k).map(|(_, v)| v.to_string()))
                        .and_then(|v| lx_core::urlencoding::decode(&v).ok().map(|s| s.into_owned()))
                };
                let target = param("u").unwrap_or_default();
                let px = param("px").and_then(|p| p.parse::<u32>().ok());
                match handle.block_on(svc.image_sized(&target, param("s").as_deref(), px)) {
                    Ok((bytes, ct)) => Response::from_data(bytes)
                        .with_header(Header::from_bytes("Content-Type", ct.as_bytes()).unwrap())
                        .with_header(Header::from_bytes("Cache-Control", "max-age=604800").unwrap()),
                    Err(e) => Response::from_string(e.to_string()).with_status_code(502),
                }
            } else if let Some(q) = url.strip_prefix("/audio?") {
                let key = q
                    .split('&')
                    .find_map(|kv| kv.split_once('=').filter(|(a, _)| *a == "k").map(|(_, v)| v.to_string()))
                    .and_then(|v| lx_core::urlencoding::decode(&v).ok().map(|s| s.into_owned()))
                    .unwrap_or_default();
                let range = req.headers().iter().find(|h| h.field.equiv("Range")).map(|h| h.value.as_str().to_string());
                let head = *req.method() == Method::Head;
                match handle.block_on(svc.audio_http(&key, range.as_deref(), head)) {
                    Ok(body) => {
                        let cl = if head { body.end.saturating_sub(body.start).saturating_add(1) } else { body.bytes.len() as u64 };
                        let mut r = Response::from_data(body.bytes)
                            .with_status_code(body.status)
                            .with_header(Header::from_bytes("Content-Type", body.mime.as_bytes()).unwrap())
                            .with_header(Header::from_bytes("Accept-Ranges", "bytes").unwrap())
                            .with_header(Header::from_bytes("Content-Length", cl.to_string().as_bytes()).unwrap());
                        if body.status == 206 {
                            let cr = format!("bytes {}-{}/{}", body.start, body.end, body.total);
                            r = r.with_header(Header::from_bytes("Content-Range", cr.as_bytes()).unwrap());
                        }
                        r
                    }
                    Err(_) => Response::from_string("not cached").with_status_code(404),
                }
            } else if url == "/call" && *req.method() == Method::Post {
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let cmd = v.get("cmd").and_then(Value::as_str).unwrap_or_default().to_string();
                let a = v.get("args").cloned().unwrap_or(json!({}));
                let out = match handle.block_on(svc.call(&cmd, a)) {
                    Ok(data) => json!({ "ok": true, "data": data }),
                    Err(e) => json!({ "ok": false, "error": format!("{e:#}") }),
                };
                Response::from_string(out.to_string()).with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
            } else {
                Response::from_string("not found").with_status_code(404)
            };
            for h in cors() {
                resp.add_header(h);
            }
            let _ = req.respond(resp);
        });
    }
}
