//! 酷狗「资源特权」接口（`gateway.kugou.com/v2/get_res_privilege/lite`）。
//!
//! 搜索和歌单接口只回 128/320/flac/Res 四档，**母带（`viper_clear`）和全景声
//! （`viper_atmos`）只有这个接口才给**，而且每一档都带自己的 hash 和文件大小。
//! 移植自 CyShineMusic `lib/core/sdk/kg_sdk.dart`（`getQualityDetails`）与
//! `lib/core/sdk/internal/kg_quality.dart`。
//!
//! 拿到的档位是「增强」：请求失败、超时一律静默跳过，搜索结果照常返回。

use lx_core::http::{client, ValueExt};
use lx_core::util::{md5_hex, now_ms, size_format};
use lx_core::*;
use std::collections::HashMap;
use std::time::Duration;

const SEED: &str = "OIlwieks28dk2k092lksi2UIkp";
const APPID: i64 = 1005;
const CLIENTVER: i64 = 20489;
const MID: &str = "0123456789abcdef0123456789abcdef";
const UA: &str = "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi";
const ENDPOINT: &str = "https://gateway.kugou.com/v2/get_res_privilege/lite";

/// 一次能查多少首（接口上限 100）。
const BATCH: usize = 100;
/// 增强请求的等待上限：超时就算了，不能拖慢搜索。
const WAIT: Duration = Duration::from_secs(4);

/// 请求的档位码，顺序照抄 CY。
const WANT: [&str; 6] = ["128", "320", "flac", "high", "viper_atmos", "viper_clear"];

/// 接口回的 quality 码 → (LX 档位, 排序值)。`high` 就是搜索里 `ResFileSize`
/// 那一档，本仓沿用 `flac24bit`，不然同一首歌会冒出两个「无损」。
fn tier(code: &str) -> Option<(&'static str, u8)> {
    match code {
        "128" => Some(("128k", 1)),
        "320" => Some(("320k", 2)),
        "flac" => Some(("flac", 3)),
        "high" => Some(("flac24bit", 4)),
        "viper_atmos" => Some(("atmos", 5)),
        "viper_clear" => Some(("master", 6)),
        _ => None,
    }
}

/// 档位排序值，用于把 `qualitys` 排回「低 → 高」。
fn rank(ty: &str) -> u8 {
    match ty {
        "128k" => 1,
        "320k" => 2,
        "flac" => 3,
        "flac24bit" => 4,
        "atmos" => 5,
        "master" => 6,
        _ => 9,
    }
}

struct Tier {
    ty: &'static str,
    size: u64,
    hash: String,
}

/// `md5(seed + 排序后的 k=v 拼接 + body + seed)`，和 CY `buildKgPrivilegeSignature` 一致。
fn signature(query: &[(&str, String)], body: &str) -> String {
    let mut pairs: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    md5_hex(format!("{SEED}{}{body}{SEED}", pairs.concat()))
}

async fn fetch(batch: &[(String, u64)]) -> Result<HashMap<String, Vec<Tier>>> {
    let time = (now_ms() / 1000).to_string();
    let query: Vec<(&str, String)> = vec![
        ("appid", APPID.to_string()),
        ("clientver", CLIENTVER.to_string()),
        ("dfid", "-".to_string()),
        ("uuid", "-".to_string()),
        ("mid", MID.to_string()),
        ("clienttime", time),
    ];
    let body = json!({
        "appid": APPID,
        "area_code": 1,
        "behavior": "play",
        "clientver": CLIENTVER,
        "need_hash_offset": 1,
        "relate": 1,
        "support_verify": 1,
        "resource": batch
            .iter()
            .map(|(hash, album)| json!({"type": "audio", "page_id": 0, "hash": hash, "album_id": album}))
            .collect::<Vec<Value>>(),
        "qualities": WANT,
    });
    // 签名覆盖的就是即将发出去的那串字节，所以自己序列化一次、原样发。
    let text = serde_json::to_string(&body)?;
    let sig = signature(&query, &text);
    let qs: String = query.iter().map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect::<Vec<_>>().join("&");
    let url = format!("{ENDPOINT}?{qs}&signature={sig}");

    let text = client()
        .post(&url)
        .header("x-router", "media.store.kugou.com")
        .header("User-Agent", UA)
        .header("Content-Type", "application/json")
        .body(text)
        .send()
        .await?
        .text()
        .await?;
    let body: Value = serde_json::from_str(text.trim().trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    if body.get("error_code").and_then(Value::as_i64).unwrap_or(0) != 0 {
        return Ok(HashMap::new());
    }
    Ok(parse(&body))
}

/// `data[].relate_goods[]` → 每个 hash 的档位表。
fn parse(body: &Value) -> HashMap<String, Vec<Tier>> {
    let mut out: HashMap<String, Vec<Tier>> = HashMap::new();
    for item in body["data"].as_array().into_iter().flatten() {
        let base = item.s("hash").trim().to_uppercase();
        if base.is_empty() {
            continue;
        }
        let mut best: HashMap<&'static str, (u8, u64, String)> = HashMap::new();
        for good in item["relate_goods"].as_array().into_iter().flatten() {
            let code = good.s("quality").trim().to_lowercase();
            let Some((ty, order)) = tier(&code) else { continue };
            let size = good["info"].u("filesize");
            if size == 0 {
                continue;
            }
            let hash = good.s("hash").trim().to_uppercase();
            // 同一档位出现多次时保留排序更靠前的
            match best.get(ty) {
                Some((prev, ..)) if *prev <= order => {}
                _ => {
                    best.insert(ty, (order, size, hash));
                }
            }
        }
        if best.is_empty() {
            continue;
        }
        let mut tiers: Vec<Tier> = best
            .into_iter()
            .map(|(ty, (_, size, hash))| Tier { ty, size, hash })
            .collect();
        tiers.sort_by_key(|t| rank(t.ty));
        out.insert(base, tiers);
    }
    out
}

/// 把这批歌曲的档位换成「详情版」：同档位覆盖，多出来的母带/全景声追加进去。
fn merge(m: &mut MusicInfo, tiers: &[Tier]) {
    for t in tiers {
        let size = size_format(t.size);
        let hash = (!t.hash.is_empty()).then(|| t.hash.clone());
        // 详情里的 hash 才是该档位真正的文件 hash（母带和 128k 不是一个），
        // 取链要靠它，所以整条替换而不是叠加。
        m.meta.qualitys.retain(|q| q.ty != t.ty);
        m.push_quality(t.ty, Some(size), hash);
    }
    m.meta.qualitys.sort_by_key(|q| rank(&q.ty));
}

/// 给搜索结果 / 歌单曲目补上母带、全景声。失败就算了，不影响原来的四档。
pub(crate) async fn enrich(list: &mut [MusicInfo]) {
    let mut albums: HashMap<String, u64> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for m in list.iter() {
        let Some(hash) = m.meta.hash.as_deref().map(|h| h.trim().to_uppercase()).filter(|h| !h.is_empty()) else {
            continue;
        };
        if albums.contains_key(&hash) {
            continue;
        }
        let album = m.meta.album_id.as_deref().and_then(|a| a.trim().parse::<u64>().ok()).unwrap_or(0);
        albums.insert(hash.clone(), album);
        order.push(hash);
    }
    if order.is_empty() {
        return;
    }

    let mut details: HashMap<String, Vec<Tier>> = HashMap::new();
    for chunk in order.chunks(BATCH) {
        let batch: Vec<(String, u64)> = chunk.iter().map(|h| (h.clone(), albums[h])).collect();
        if let Ok(Ok(found)) = tokio::time::timeout(WAIT, fetch(&batch)).await {
            details.extend(found);
        }
    }
    if details.is_empty() {
        return;
    }
    for m in list.iter_mut() {
        let Some(hash) = m.meta.hash.as_deref().map(|h| h.trim().to_uppercase()) else { continue };
        if let Some(tiers) = details.get(&hash) {
            merge(m, tiers);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_master_and_atmos() {
        // 真实响应形状（2026-12 抓的《晴天》：128/320/flac/high/viper_atmos/viper_clear）
        let body: Value = serde_json::from_str(
            r#"{"error_code":0,"data":[{"hash":"B3A52A7A958BF0AED0EBFBA2E9A818B7","relate_goods":[
                {"quality":"128","hash":"B3A52A7A958BF0AED0EBFBA2E9A818B7","info":{"filesize":4317292}},
                {"quality":"320","hash":"1B56126A8A03924F1DD066259C095CBC","info":{"filesize":10792943}},
                {"quality":"flac","hash":"0A69169202DE95AAF24A9944CCF0730D","info":{"filesize":31633244}},
                {"quality":"high","hash":"D667BC5EE93F201126697CB3BA745009","info":{"filesize":55397039}},
                {"quality":"viper_atmos","hash":"B4CCEC6B1AA2018106A9BED663AAB332","info":{"filesize":72293078}},
                {"quality":"viper_clear","hash":"A10DE94CD50C61E22790A3E7A0C0DD71","info":{"filesize":121767659}}
            ]}]}"#,
        )
        .unwrap();
        let map = parse(&body);
        let tiers = &map["B3A52A7A958BF0AED0EBFBA2E9A818B7"];
        let names: Vec<_> = tiers.iter().map(|t| t.ty).collect();
        assert_eq!(names, ["128k", "320k", "flac", "flac24bit", "atmos", "master"]);
        assert_eq!(tiers.last().unwrap().size, 121_767_659);
        assert_eq!(tiers.last().unwrap().hash, "A10DE94CD50C61E22790A3E7A0C0DD71");

        let mut m = MusicInfo::online("kg", "20505418", "晴天", "周杰伦");
        m.meta.album_id = Some("966846".into());
        merge(&mut m, tiers);
        // 排序仍是低 → 高，母带在最后，size 用平台的真实值
        assert_eq!(m.meta.qualitys.last().unwrap().ty, "master");
        assert_eq!(m.meta.qualitys.last().unwrap().size.as_deref(), Some("116.13MB"));
        assert_eq!(m.meta._qualitys["master"].hash.as_deref(), Some("A10DE94CD50C61E22790A3E7A0C0DD71"));
    }

    #[test]
    fn ignores_unknown_codes_and_zero_sizes() {
        let body: Value = serde_json::from_str(
            r#"{"error_code":0,"data":[{"hash":"ABC","relate_goods":[
                {"quality":"viper_tape","info":{"filesize":999}},
                {"quality":"master","info":{"filesize":0}}
            ]}]}"#,
        )
        .unwrap();
        assert!(parse(&body).is_empty());
    }
}
