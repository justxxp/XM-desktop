//! Rust functions exposed to the sandbox as `__native.*` (hidden by the prelude).

use crate::{HttpReply, LogLine, Msg, Shared, UpdateAlert};
use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyInit, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use md5::{Digest, Md5};
use num_bigint::BigUint;
use rquickjs::{Ctx, Exception, Function, Object};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

type Replies = Rc<RefCell<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

pub(crate) struct Natives {
    pub tx: mpsc::Sender<Msg>,
    pub handle: tokio::runtime::Handle,
    pub shared: Arc<Mutex<Shared>>,
    pub init_tx: Rc<RefCell<Option<oneshot::Sender<Result<Value, String>>>>>,
    pub replies: Replies,
    pub aborts: Rc<RefCell<HashMap<u64, tokio::task::AbortHandle>>>,
}

pub(crate) fn push_log(shared: &Arc<Mutex<Shared>>, level: &str, message: &str) {
    if let Ok(mut s) = shared.lock() {
        if s.logs.len() > 500 {
            s.logs.drain(..100);
        }
        s.logs.push(LogLine { level: level.into(), message: message.chars().take(2000).collect() });
    }
}

fn throw<'js>(ctx: &Ctx<'js>, e: impl std::fmt::Display) -> rquickjs::Error {
    Exception::throw_message(ctx, &e.to_string())
}

impl Natives {
    pub fn install<'js>(&self, ctx: &Ctx<'js>) -> rquickjs::Result<()> {
        let n = Object::new(ctx.clone())?;

        let shared = self.shared.clone();
        n.set("log", Function::new(ctx.clone(), move |level: String, msg: String| push_log(&shared, &level, &msg))?)?;

        let tx = self.tx.clone();
        let handle = self.handle.clone();
        n.set(
            "setTimer",
            Function::new(ctx.clone(), move |id: f64, ms: f64| {
                let tx = tx.clone();
                let ms = if ms.is_finite() && ms > 0.0 { ms.min(86_400_000.0) as u64 } else { 0 };
                handle.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    let _ = tx.send(Msg::Timer { id: id as u64 });
                });
            })?,
        )?;

        let tx = self.tx.clone();
        let handle = self.handle.clone();
        let aborts = self.aborts.clone();
        n.set(
            "request",
            Function::new(
                ctx.clone(),
                move |id: f64, url: String, method: String, headers_json: String, body_b64: Option<String>, timeout_ms: f64| {
                    let id = id as u64;
                    let tx = tx.clone();
                    let headers: Vec<(String, String)> = serde_json::from_str::<Map<String, Value>>(&headers_json)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(k, v)| (k, v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))
                        .collect();
                    let body = body_b64.and_then(|b| B64.decode(b).ok());
                    let timeout = Duration::from_millis(timeout_ms.clamp(1000.0, 60_000.0) as u64);
                    let task = handle.spawn(async move {
                        let result = if !(url.starts_with("http://") || url.starts_with("https://")) {
                            Err("Only http(s) URLs are allowed".to_string())
                        } else {
                            match lx_core::http::request(&method, &url, &headers, body, Some(timeout)).await {
                                Ok((status, hdrs, bytes)) => Ok(HttpReply {
                                    status,
                                    status_text: reqwest_reason(status),
                                    headers_json: headers_to_json(&hdrs),
                                    body_b64: B64.encode(bytes),
                                }),
                                Err(e) => Err(format!("{e:#}")),
                            }
                        };
                        let _ = tx.send(Msg::Http { id, result });
                    });
                    let mut a = aborts.borrow_mut();
                    a.retain(|_, h| !h.is_finished());
                    a.insert(id, task.abort_handle());
                },
            )?,
        )?;

        let aborts = self.aborts.clone();
        n.set(
            "cancel",
            Function::new(ctx.clone(), move |id: f64| {
                if let Some(h) = aborts.borrow_mut().remove(&(id as u64)) {
                    h.abort();
                }
            })?,
        )?;

        let shared = self.shared.clone();
        let init_tx = self.init_tx.clone();
        n.set(
            "emit",
            Function::new(ctx.clone(), move |kind: String, json: String| {
                let v: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
                match kind.as_str() {
                    "inited" => {
                        if let Some(t) = init_tx.borrow_mut().take() {
                            let _ = t.send(if v.is_null() { Err("Missing required parameter init info".into()) } else { Ok(v) });
                        }
                    }
                    "updateAlert" => {
                        if let Ok(mut s) = shared.lock() {
                            let mut log = v.get("log").and_then(Value::as_str).unwrap_or_default().to_string();
                            if log.chars().count() > 1024 {
                                log = log.chars().take(1024).collect::<String>() + "...";
                            }
                            let update_url = v.get("updateUrl").and_then(Value::as_str).filter(|u| u.len() <= 1024 && u.starts_with("http")).map(String::from);
                            s.alert = Some(UpdateAlert { log, update_url });
                        }
                    }
                    _ => {}
                }
            })?,
        )?;

        let replies = self.replies.clone();
        n.set(
            "respond",
            Function::new(ctx.clone(), move |key: f64, ok: bool, payload: String| {
                if let Some(r) = replies.borrow_mut().remove(&(key as u64)) {
                    let _ = r.send(if ok { Ok(serde_json::from_str(&payload).unwrap_or(Value::Null)) } else { Err(payload) });
                }
            })?,
        )?;

        n.set(
            "aes",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, mode: String, data: String, key: String, iv: String| -> rquickjs::Result<String> {
                aes_encrypt(&mode, &data, &key, &iv).map_err(|e| throw(&ctx, e))
            })?,
        )?;
        n.set(
            "rsa",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, data: String, pem: String| -> rquickjs::Result<String> {
                rsa_no_padding(&data, &pem).map_err(|e| throw(&ctx, e))
            })?,
        )?;
        n.set(
            "md5",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, data: String| -> rquickjs::Result<String> {
                let bytes = B64.decode(data).map_err(|e| throw(&ctx, e))?;
                Ok(hex::encode(Md5::digest(&bytes)))
            })?,
        )?;
        n.set(
            "randomBytes",
            Function::new(ctx.clone(), |size: f64| {
                let size = (size.max(0.0) as usize).min(1 << 20);
                let mut buf = vec![0u8; size];
                rand::Rng::fill(&mut rand::thread_rng(), &mut buf[..]);
                B64.encode(buf)
            })?,
        )?;
        n.set(
            "inflate",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, data: String| -> rquickjs::Result<String> {
                let bytes = B64.decode(data).map_err(|e| throw(&ctx, e))?;
                let mut out = Vec::new();
                flate2::read::ZlibDecoder::new(&bytes[..]).read_to_end(&mut out).map_err(|e| throw(&ctx, e))?;
                Ok(B64.encode(out))
            })?,
        )?;
        n.set(
            "deflate",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, data: String| -> rquickjs::Result<String> {
                let bytes = B64.decode(data).map_err(|e| throw(&ctx, e))?;
                let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                enc.write_all(&bytes).map_err(|e| throw(&ctx, e))?;
                Ok(B64.encode(enc.finish().map_err(|e| throw(&ctx, e))?))
            })?,
        )?;

        ctx.globals().set("__native", n)?;
        Ok(())
    }
}

fn reqwest_reason(status: u16) -> String {
    lx_core::reqwest::StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()).unwrap_or("").to_string()
}

/// needle-style headers: lowercase names, repeated `set-cookie` as an array.
fn headers_to_json(hdrs: &[(String, String)]) -> String {
    let mut m = Map::new();
    for (k, v) in hdrs {
        let k = k.to_lowercase();
        match m.get_mut(&k) {
            Some(Value::Array(a)) => a.push(Value::String(v.clone())),
            Some(prev) if k == "set-cookie" => {
                let p = prev.take();
                *prev = Value::Array(vec![p, Value::String(v.clone())]);
            }
            Some(Value::String(s)) => {
                s.push_str(", ");
                s.push_str(v);
            }
            _ => {
                let val = if k == "set-cookie" { Value::Array(vec![Value::String(v.clone())]) } else { Value::String(v.clone()) };
                m.insert(k, val);
            }
        }
    }
    Value::Object(m).to_string()
}

/// Node `createCipheriv(mode, key, iv)` + final, default PKCS#7 padding.
pub(crate) fn aes_encrypt(mode: &str, data: &str, key: &str, iv: &str) -> Result<String, String> {
    let data = B64.decode(data).map_err(|e| e.to_string())?;
    let key = B64.decode(key).map_err(|e| e.to_string())?;
    let iv = B64.decode(iv).map_err(|e| e.to_string())?;
    let mode = mode.to_lowercase();
    let bad_key = |_| format!("Invalid key length for {mode}");
    macro_rules! cbc {
        ($c:ty) => {
            cbc::Encryptor::<$c>::new_from_slices(&key, &iv).map_err(|_| format!("Invalid key/iv length for {mode}"))?.encrypt_padded_vec_mut::<Pkcs7>(&data)
        };
    }
    macro_rules! ecb {
        ($c:ty) => {
            ecb::Encryptor::<$c>::new_from_slice(&key).map_err(bad_key)?.encrypt_padded_vec_mut::<Pkcs7>(&data)
        };
    }
    let out = match mode.as_str() {
        "aes-128-cbc" => cbc!(aes::Aes128),
        "aes-192-cbc" => cbc!(aes::Aes192),
        "aes-256-cbc" => cbc!(aes::Aes256),
        "aes-128-ecb" => ecb!(aes::Aes128),
        "aes-192-ecb" => ecb!(aes::Aes192),
        "aes-256-ecb" => ecb!(aes::Aes256),
        other => return Err(format!("Unsupported cipher: {other}")),
    };
    Ok(B64.encode(out))
}

/// Node `publicEncrypt({ key, padding: RSA_NO_PADDING }, leftPad(buffer))`.
pub(crate) fn rsa_no_padding(data: &str, pem: &str) -> Result<String, String> {
    let data = B64.decode(data).map_err(|e| e.to_string())?;
    let (n, e) = parse_rsa_public_key(pem)?;
    let k = n.len();
    if data.len() > k {
        return Err("data too large for key size".into());
    }
    let mut m = vec![0u8; k - data.len()];
    m.extend_from_slice(&data);
    let c = BigUint::from_bytes_be(&m).modpow(&BigUint::from_bytes_be(&e), &BigUint::from_bytes_be(&n));
    let mut out = c.to_bytes_be();
    if out.len() < k {
        let mut padded = vec![0u8; k - out.len()];
        padded.append(&mut out);
        out = padded;
    }
    Ok(B64.encode(out))
}

/// Returns (modulus, exponent) from a PEM "PUBLIC KEY" (SPKI) or "RSA PUBLIC KEY" (PKCS#1).
fn parse_rsa_public_key(pem: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>().split_whitespace().collect();
    let der = B64.decode(body).map_err(|e| format!("bad PEM: {e}"))?;
    let (tag, outer, _) = tlv(&der, 0)?;
    if tag != 0x30 {
        return Err("bad key: not a sequence".into());
    }
    let (t1, c1, next) = tlv(outer, 0)?;
    let seq = if t1 == 0x02 {
        outer
    } else {
        // SPKI: AlgorithmIdentifier, then BIT STRING wrapping RSAPublicKey.
        let _ = c1;
        let (t2, bits, _) = tlv(outer, next)?;
        if t2 != 0x03 || bits.is_empty() {
            return Err("bad key: missing bit string".into());
        }
        let (t3, inner, _) = tlv(&bits[1..], 0)?;
        if t3 != 0x30 {
            return Err("bad key: inner sequence".into());
        }
        inner
    };
    let (tn, n, after_n) = tlv(seq, 0)?;
    let (te, e, _) = tlv(seq, after_n)?;
    if tn != 0x02 || te != 0x02 {
        return Err("bad key: integers".into());
    }
    let strip = |v: &[u8]| v.iter().skip_while(|b| **b == 0).copied().collect::<Vec<u8>>();
    Ok((strip(n), strip(e)))
}

/// One DER TLV at `pos`: (tag, content, next position).
fn tlv(buf: &[u8], pos: usize) -> Result<(u8, &[u8], usize), String> {
    let err = || "bad DER".to_string();
    let tag = *buf.get(pos).ok_or_else(err)?;
    let first = *buf.get(pos + 1).ok_or_else(err)? as usize;
    let (len, hdr) = if first < 0x80 {
        (first, 2)
    } else {
        let nb = first & 0x7f;
        if nb == 0 || nb > 4 {
            return Err(err());
        }
        let mut l = 0usize;
        for i in 0..nb {
            l = (l << 8) | *buf.get(pos + 2 + i).ok_or_else(err)? as usize;
        }
        (l, 2 + nb)
    };
    let start = pos + hdr;
    let end = start.checked_add(len).filter(|e| *e <= buf.len()).ok_or_else(err)?;
    Ok((tag, &buf[start..end], end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_matches_node() {
        // node -e "c=require('crypto').createCipheriv('aes-128-cbc','0CoJUm6Qyw8W8jud','0102030405060708');console.log(Buffer.concat([c.update('hello'),c.final()]).toString('base64'))"
        let out = aes_encrypt(
            "aes-128-cbc",
            &B64.encode("hello"),
            &B64.encode("0CoJUm6Qyw8W8jud"),
            &B64.encode("0102030405060708"),
        )
        .unwrap();
        assert_eq!(out.len(), 24);
        let ecb = aes_encrypt("aes-128-ecb", &B64.encode("hello"), &B64.encode("e82ckenh8dichen8"), "").unwrap();
        assert_eq!(B64.decode(ecb).unwrap().len(), 16);
    }

    #[test]
    fn rsa_netease_key() {
        let pem = "-----BEGIN PUBLIC KEY-----\nMIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDgtQn2JZ34ZC28NWYpAUd98iZ37BUrX/aKzmFbt7clFSs6sXqHauqKWqdtLkF2KexO40H1YTX8z2lSgBBOAxLsvaklV8k4cBFK9snQXE9/DDaFt6Rr7iVZMldczhC0JNgTz+SHXT6CBHuX3e9SdB1Ua44oncaTWz7OBGLbCiK45wIDAQAB\n-----END PUBLIC KEY-----";
        let (n, e) = parse_rsa_public_key(pem).unwrap();
        assert_eq!(n.len(), 128);
        assert_eq!(e, vec![1, 0, 1]);
        let out = rsa_no_padding(&B64.encode("abcdefghijklmnop"), pem).unwrap();
        assert_eq!(B64.decode(out).unwrap().len(), 128);
    }
}

#[cfg(test)]
mod node_parity {
    use super::*;
    #[test]
    fn matches_node_crypto() {
        // Expected values printed by Node 22 `crypto` with the same inputs.
        assert_eq!("+J9Q3vLzLGFuqlWFQh3T3A==", aes_encrypt("aes-128-cbc", &B64.encode("hello"), &B64.encode("0CoJUm6Qyw8W8jud"), &B64.encode("0102030405060708")).unwrap());
        assert_eq!("MynKuo+1Yf8AhqWCPRT1KQ==", aes_encrypt("aes-128-ecb", &B64.encode("hello"), &B64.encode("e82ckenh8dichen8"), "").unwrap());
        let pem = "-----BEGIN PUBLIC KEY-----\nMIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDgtQn2JZ34ZC28NWYpAUd98iZ37BUrX/aKzmFbt7clFSs6sXqHauqKWqdtLkF2KexO40H1YTX8z2lSgBBOAxLsvaklV8k4cBFK9snQXE9/DDaFt6Rr7iVZMldczhC0JNgTz+SHXT6CBHuX3e9SdB1Ua44oncaTWz7OBGLbCiK45wIDAQAB\n-----END PUBLIC KEY-----";
        assert_eq!("nfSzHByKkza657EtF77yquv/QPhnuHWTXUpcQyRZ", &rsa_no_padding(&B64.encode("abcdefghijklmnop"), pem).unwrap()[..40]);
    }
}
