//! 网易云音质补档：歌曲详情接口 `/api/song/music/detail/get`（经 `eapi/batch` 加密）。
//!
//! 搜索接口（`cloudsearch/pc`）只回 `l/h/sq`，`hr`（Hi-Res）靠
//! `privilege.maxBrLevel`，而**母带 `jm`、全景声 `je`、全景声 Plus `sk` 搜索
//! 里根本没有**。这个接口一次能把 7 档全给出来，而且每档带真实文件大小。
//! 移植自 CyShineMusic `lib/core/sdk/internal/wy_quality.dart` +
//! `wy_sdk.dart::_getQualityDetails`。
//!
//! 失败一律静默：搜索照常返回它自己带的档位。

use crate::crypto;
use lx_core::http::{post_form, ValueExt};
use lx_core::util::size_format;
use lx_core::*;
use std::collections::HashMap;

const ENDPOINT: &str = "https://interface.music.163.com/eapi/batch";
const PATH: &str = "/api/song/music/detail/get";
const WHOLE_PATH: &str = "/api/batch";
const DETAIL_UA: &str = "NeteaseMusic/9.1.40.250128161425(9001040);Dalvik/2.1.0 (Linux; U; Android 14)";
const COOKIE: &str = "os=android; appver=9.1.40;";
/// 一次查多少首。CY 没分批，但几百首的 payload 会顶到接口上限。
const BATCH: usize = 50;

/// 档位码 → XM 的档位名。`hr` 归到 `flac24bit`，和搜索侧 `maxBrLevel == hires`
/// 那条路保持一致，不然同一首歌会出现两个「无损」。
const TIERS: [(&str, &str); 7] = [
    ("l", "128k"),
    ("h", "320k"),
    ("sq", "flac"),
    ("hr", "flac24bit"),
    ("je", "atmos"),
    ("sk", "atmos_plus"),
    ("jm", "master"),
];

fn rank(ty: &str) -> u8 {
    match ty {
        "128k" => 1,
        "320k" => 2,
        "flac" => 3,
        "flac24bit" => 4,
        "atmos" => 5,
        "atmos_plus" => 6,
        "master" => 7,
        _ => 9,
    }
}

pub(crate) async fn enrich(list: &mut [MusicInfo]) {
    let ids: Vec<String> = {
        let mut seen = std::collections::HashSet::new();
        list.iter().map(|m| m.meta.song_id.clone()).filter(|id| !id.is_empty() && seen.insert(id.clone())).collect()
    };
    if ids.is_empty() {
        return;
    }
    // 批次并发发出去；整段的外层超时由调用方（lx-service）兜。
    let mut found: HashMap<String, Vec<(&'static str, u64)>> = HashMap::new();
    for got in futures::future::join_all(ids.chunks(BATCH).map(fetch)).await.into_iter().flatten() {
        found.extend(got);
    }
    if found.is_empty() {
        return;
    }
    for m in list.iter_mut() {
        let Some(tiers) = found.get(&m.meta.song_id) else { continue };
        for (ty, size) in tiers {
            m.meta.qualitys.retain(|q| q.ty != *ty);
            m.push_quality(ty, Some(size_format(*size)), None);
        }
        m.meta.qualitys.sort_by_key(|q| rank(&q.ty));
    }
}

fn batch_payload(ids: &[String]) -> Value {
    let mut map = serde_json::Map::new();
    for (i, id) in ids.iter().enumerate() {
        // 键要唯一：`/api/song/music/detail/get` + `/` * i（CY `buildWyQualityBatchPayload`）
        let key = format!("{PATH}{}", "/".repeat(i));
        map.insert(key, Value::String(json!({ "songId": id }).to_string()));
    }
    Value::Object(map)
}

async fn fetch(ids: &[String]) -> Result<HashMap<String, Vec<(&'static str, u64)>>> {
    let data = batch_payload(ids);
    let params = crypto::eapi(WHOLE_PATH, &data.to_string());
    let body = post_form(
        ENDPOINT,
        &[("params", &params)],
        &[("User-Agent", DETAIL_UA), ("Cookie", COOKIE), ("Content-Type", "application/x-www-form-urlencoded")],
    )
    .await?;
    Ok(parse(&body))
}

/// 响应形如 `{"/api/song/music/detail/get": {"code":200,"data":{"songId":…,"jm":{…}}}}`，
/// 每个键是一首。`parseWyBatchQualityDetails` 同款遍历。
fn parse(body: &Value) -> HashMap<String, Vec<(&'static str, u64)>> {
    let mut out = HashMap::new();
    let Some(obj) = body.as_object() else { return out };
    for value in obj.values() {
        let data = &value["data"];
        let id = data.s("songId");
        if id.is_empty() {
            continue;
        }
        let mut tiers: Vec<(&'static str, u64)> = Vec::new();
        for (code, ty) in TIERS {
            let size = data[code].u("size");
            if size == 0 {
                continue;
            }
            tiers.push((ty, size));
        }
        if !tiers.is_empty() {
            out.insert(id, tiers);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_seven_tiers() {
        // 真实响应（2026-12 抓的《Neon》（id 1901371647），7 档全在）
        let body: Value = serde_json::from_str(
            r#"{"/api/song/music/detail/get":{"code":200,"data":{"songId":1901371647,
                "l":{"size":4096941,"br":128001},"h":{"size":10242285,"br":320001},
                "sq":{"size":29042180,"br":907568},"hr":{"size":53648976,"br":1676530},
                "je":{"size":92119436,"br":2878732},"sk":{"size":27333130,"br":854160},
                "jm":{"size":162725216,"br":5085163}}}}"#,
        )
        .unwrap();
        let map = parse(&body);
        let tiers = &map["1901371647"];
        let names: Vec<_> = tiers.iter().map(|t| t.0).collect();
        assert_eq!(names, ["128k", "320k", "flac", "flac24bit", "atmos", "atmos_plus", "master"]);

        let mut m = MusicInfo::online("wy", "1901371647", "Neon", "x");
        for (ty, size) in tiers {
            m.push_quality(ty, Some(size_format(*size)), None);
        }
        m.meta.qualitys.sort_by_key(|q| rank(&q.ty));
        assert_eq!(m.meta.qualitys.last().unwrap().ty, "master");
        assert_eq!(m.meta.qualitys.last().unwrap().size.as_deref(), Some("155.19MB"));
    }

    #[test]
    fn payload_keys_are_unique() {
        let ids: Vec<String> = (0..3).map(|i| i.to_string()).collect();
        let p = batch_payload(&ids);
        let keys: Vec<&String> = p.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["/api/song/music/detail/get", "/api/song/music/detail/get/", "/api/song/music/detail/get//"]);
    }
}
