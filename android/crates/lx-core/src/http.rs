//! One shared HTTP client (rustls, gzip/brotli, cookies) and small request helpers.

use anyhow::{Context, Result};
use once_cell::sync::Lazy;
use reqwest::{header::HeaderMap, Client, Method};
use serde_json::Value;
use std::time::Duration;

pub const UA_DESKTOP: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
pub const UA_MOBILE: &str =
    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Mobile/15E148 Safari/604.1";

static CLIENT: Lazy<Client> = Lazy::new(|| {
    Client::builder()
        .user_agent(UA_DESKTOP)
        .cookie_store(true)
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .expect("http client")
});

/// The shared client. Platform code may build requests on it directly.
pub fn client() -> &'static Client {
    &CLIENT
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut h = HeaderMap::new();
    for (k, v) in pairs {
        if let (Ok(k), Ok(v)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            h.insert(k, v);
        }
    }
    h
}

/// GET and return the body as text.
pub async fn get_text(url: &str, hdrs: &[(&str, &str)]) -> Result<String> {
    let resp = client().get(url).headers(headers(hdrs)).send().await.with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        anyhow::bail!("GET {url} -> {status}: {}", text.chars().take(200).collect::<String>());
    }
    Ok(text)
}

/// GET and return raw bytes.
pub async fn get_bytes(url: &str, hdrs: &[(&str, &str)]) -> Result<Vec<u8>> {
    let resp = client().get(url).headers(headers(hdrs)).send().await.with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    let b = resp.bytes().await?.to_vec();
    if !status.is_success() {
        anyhow::bail!("GET {url} -> {status}");
    }
    Ok(b)
}

/// GET and parse JSON. Tolerates JSONP wrappers like `callback({...})`.
pub async fn get_json(url: &str, hdrs: &[(&str, &str)]) -> Result<Value> {
    let text = get_text(url, hdrs).await?;
    parse_json_loose(&text).with_context(|| format!("JSON from {url}"))
}

/// POST a JSON body, parse JSON reply.
pub async fn post_json(url: &str, body: &Value, hdrs: &[(&str, &str)]) -> Result<Value> {
    let resp = client()
        .post(url)
        .headers(headers(hdrs))
        .json(body)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let text = resp.text().await?;
    parse_json_loose(&text).with_context(|| format!("JSON from {url}"))
}

/// POST `application/x-www-form-urlencoded`, parse JSON reply.
pub async fn post_form(url: &str, form: &[(&str, &str)], hdrs: &[(&str, &str)]) -> Result<Value> {
    let resp = client()
        .post(url)
        .headers(headers(hdrs))
        .form(form)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let text = resp.text().await?;
    parse_json_loose(&text).with_context(|| format!("JSON from {url}"))
}

/// Generic request used by the custom-source runtime.
pub async fn request(
    method: &str,
    url: &str,
    hdrs: &[(String, String)],
    body: Option<Vec<u8>>,
    timeout: Option<Duration>,
) -> Result<(u16, Vec<(String, String)>, Vec<u8>)> {
    let method = Method::from_bytes(method.to_uppercase().as_bytes()).unwrap_or(Method::GET);
    let mut rb = client().request(method, url);
    for (k, v) in hdrs {
        rb = rb.header(k.as_str(), v.as_str());
    }
    if let Some(b) = body {
        rb = rb.body(b);
    }
    if let Some(t) = timeout {
        rb = rb.timeout(t);
    }
    let resp = rb.send().await.with_context(|| format!("request {url}"))?;
    let status = resp.status().as_u16();
    let out_headers = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or_default().to_string()))
        .collect();
    let bytes = resp.bytes().await?.to_vec();
    Ok((status, out_headers, bytes))
}

/// Parses JSON, also when wrapped in a JSONP callback or prefixed by junk.
pub fn parse_json_loose(text: &str) -> Result<Value> {
    let t = text.trim().trim_start_matches('\u{feff}');
    if let Ok(v) = serde_json::from_str(t) {
        return Ok(v);
    }
    let start = t.find(['{', '[']).context("no JSON start")?;
    let end = t.rfind(['}', ']']).context("no JSON end")?;
    Ok(serde_json::from_str(&t[start..=end])?)
}

/// Small accessors for loosely typed JSON.
pub trait ValueExt {
    fn s(&self, key: &str) -> String;
    fn u(&self, key: &str) -> u64;
}

impl ValueExt for Value {
    /// String field; numbers are stringified, missing -> "".
    fn s(&self, key: &str) -> String {
        match self.get(key) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    }
    /// Unsigned field; numeric strings are parsed, missing -> 0.
    fn u(&self, key: &str) -> u64 {
        match self.get(key) {
            Some(Value::Number(n)) => n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)).unwrap_or(0),
            Some(Value::String(s)) => s.trim().parse::<f64>().map(|f| f as u64).unwrap_or(0),
            _ => 0,
        }
    }
}
