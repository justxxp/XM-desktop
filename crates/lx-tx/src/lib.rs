//! QQ音乐 (tx) adapter. Ported from LX Music `src/renderer/utils/musicSdk/tx` (Apache-2.0).
//!
//! Every platform crate exposes exactly these functions; `lx-service` dispatches to them.

mod lyric;
mod qrc;

pub use qrc::decode_qrc;

use base64::Engine;
use lx_core::http::{client, get_json, get_text, parse_json_loose, post_json, ValueExt};
use lx_core::regex::Regex;
use lx_core::util::{decode_name, format_play_count, format_play_time, join_singers, size_format};
use lx_core::*;
use once_cell::sync::Lazy;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::sync::Mutex;

pub const SOURCE: &str = "tx";

const MUSICU: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const MUSICU_GET: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg?loginUin=0&hostUin=0&format=json&inCharset=utf-8&outCharset=utf-8&notice=0&platform=wk_v15.json&needNewCode=0&data=";
const UA_IE9: &str = "Mozilla/5.0 (compatible; MSIE 9.0; Windows NT 6.1; WOW64; Trident/5.0)";
const LIST_LIMIT: u32 = 36;
const BOARD_LIMIT: u32 = 300;

// ---------------------------------------------------------------- signing

/// `zzc` request signature (LX `tx/utils/crypto.js`).
fn zzc_sign(text: &str) -> String {
    const P1: [usize; 8] = [23, 14, 6, 36, 16, 40, 7, 19];
    const P2: [usize; 8] = [16, 1, 32, 12, 19, 27, 8, 5];
    const SCRAMBLE: [u8; 20] = [89, 39, 179, 150, 218, 82, 58, 252, 177, 52, 186, 123, 120, 64, 242, 133, 143, 161, 121, 179];
    let digest = Sha1::digest(text.as_bytes());
    let hash = hex::encode(digest);
    // Index 40 is past the 40-char hash; JS yields `undefined`, which joins as "".
    let pick = |idx: &[usize]| idx.iter().filter_map(|&i| hash.get(i..i + 1)).collect::<String>();
    let part3: Vec<u8> = SCRAMBLE.iter().zip(digest.iter()).map(|(s, h)| s ^ h).collect();
    let b64: String = base64::engine::general_purpose::STANDARD
        .encode(part3)
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '+' | '='))
        .collect();
    format!("zzc{}{b64}{}", pick(&P1), pick(&P2)).to_lowercase()
}

/// POST to the signed `musics.fcg` endpoint; the signature covers the exact body text.
async fn signed_request(data: &Value) -> Result<Value> {
    let body = serde_json::to_string(data)?;
    let url = format!("https://u.y.qq.com/cgi-bin/musics.fcg?sign={}", zzc_sign(&body));
    let text = client()
        .post(&url)
        .header("User-Agent", "QQMusic 14090508(android 12)")
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .context("tx signed request")?
        .text()
        .await?;
    parse_json_loose(&text).context("tx signed request: bad JSON")
}

/// GET `musicu.fcg?data=<json>` (used by the playlist square); retries until `code == 0`.
async fn musicu_get(data: &Value) -> Result<Value> {
    let url = format!("{MUSICU_GET}{}", urlencoding::encode(&data.to_string()));
    let mut last_err = anyhow!("tx musicu GET failed");
    for _ in 0..3 {
        match get_json(&url, &[]).await {
            Ok(v) if code_ok(&v) => return Ok(v),
            Ok(v) => last_err = anyhow!("tx musicu GET: code {}", v["code"]),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

fn code_ok(v: &Value) -> bool {
    v.get("code").and_then(Value::as_i64) == Some(0)
}

// ---------------------------------------------------------------- songs

/// Song object from search / chart / playlist APIs -> `MusicInfo`.
fn to_music_info(item: &Value) -> Option<MusicInfo> {
    let mid = item.s("mid");
    if mid.is_empty() {
        return None;
    }
    let singers = item["singer"].as_array().map(Vec::as_slice).unwrap_or_default();
    let singer = join_singers(singers.iter().map(|s| s.s("name")));
    let mut m = MusicInfo::online(SOURCE, mid, item.s("title"), singer);
    let secs = item.u("interval");
    m.interval = (secs > 0).then(|| format_play_time(secs));

    let album = &item["album"];
    let (album_mid, album_name) = (album.s("mid"), album.s("name"));
    m.meta.pic_url = if !album_mid.is_empty() && album_name != "空" && !album_name.is_empty() {
        Some(album_pic(&album_mid))
    } else {
        singers.first().map(|s| s.s("mid")).filter(|s| !s.is_empty()).map(|s| singer_pic(&s))
    };
    m.meta.album_name = album_name;
    m.meta.album_id = Some(album_mid.clone());
    m.meta.album_mid = Some(album_mid);
    m.meta.tx_id = item["id"].as_i64();

    let file = &item["file"];
    let media_mid = file.s("media_mid");
    m.meta.str_media_mid = (!media_mid.is_empty()).then_some(media_mid);
    for (key, ty) in [("size_128mp3", "128k"), ("size_320mp3", "320k"), ("size_flac", "flac"), ("size_hires", "flac24bit")] {
        let size = file.u(key);
        if size != 0 {
            m.push_quality(ty, Some(size_format(size)), None);
        }
    }
    // 母带 / 全景声 / 全景声 Plus 不在 `size_*` 里，走并行的 `size_new` + `vs`：
    // QQ 定义 master=size_new[0]、atmos(2.0)=size_new[1]、atmos(5.1)=size_new[2]，
    // 旧版客户端分别配 vs[3]、vs[4]、vs[4]；`vs` 里那串就是该档位的媒体 mid，
    // 为空说明这歌没有这一档。移植自 CY `tx_quality.dart::parseTxQualityOptions`。
    let vs = item["vs"].as_array().cloned().unwrap_or_default();
    let size_new = file["size_new"].as_array().cloned().unwrap_or_default();
    let mid_at = |i: usize| vs.get(i).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let size_at = |i: usize| size_new.get(i).and_then(Value::as_u64);
    for (ty, size_i, vs_i) in [("master", 0, 3), ("atmos", 1, 4), ("atmos_plus", 2, 4)] {
        let (Some(size), Some(mid)) = (size_at(size_i), mid_at(vs_i)) else { continue };
        if size == 0 {
            continue;
        }
        m.push_quality(ty, Some(size_format(size)), Some(mid));
    }
    Some(m)
}

fn to_music_list(list: &Value) -> Vec<MusicInfo> {
    list.as_array().map(|a| a.iter().filter_map(to_music_info).collect()).unwrap_or_default()
}

/// 专辑详情里的曲目是另一套字段（`songmid/songname/size128…`），搜索那边是
/// `mid/title/file.*`。直接丢给 `to_music_info` 会因缺 `mid` 每首都被丢掉 ——
/// 这就是「QQ 音乐点专辑进去什么都没有」的原因。
fn album_track_to_info(item: &Value, album_mid: &str, album_name: &str, singer: &str) -> Option<MusicInfo> {
    let mid = item.s("songmid");
    if mid.is_empty() {
        return None;
    }
    let mut m = MusicInfo::online(SOURCE, mid, item.s("songname"), singer);
    let secs = item.u("interval");
    m.interval = (secs > 0).then(|| format_play_time(secs));
    m.meta.pic_url = Some(album_pic(album_mid));
    m.meta.album_name = album_name.to_string();
    m.meta.album_id = Some(album_mid.to_string());
    m.meta.album_mid = Some(album_mid.to_string());
    m.meta.tx_id = item["songid"].as_i64();
    let media = item.s("strMediaMid");
    m.meta.str_media_mid = (!media.is_empty()).then_some(media);
    for (key, ty) in [("size128", "128k"), ("size320", "320k"), ("sizeflac", "flac")] {
        let size = item.u(key);
        if size != 0 {
            m.push_quality(ty, Some(size_format(size)), None);
        }
    }
    Some(m)
}

fn album_pic(album_mid: &str) -> String {
    format!("https://y.gtimg.cn/music/photo_new/T002R500x500M000{album_mid}.jpg")
}

fn singer_pic(singer_mid: &str) -> String {
    format!("https://y.gtimg.cn/music/photo_new/T001R500x500M000{singer_mid}.jpg")
}

/// `music.pf_song_detail_svr` track info for a songmid (LX `tx/musicInfo.js`).
async fn song_detail(songmid: &str) -> Result<Value> {
    Ok(song_detail_data(songmid).await?["track_info"].clone())
}

/// Full `data` of the detail call: `track_info` plus the `info` block that carries
/// company / genre / language / intro / pub_time — the desktop tray only uses track_info.
async fn song_detail_data(songmid: &str) -> Result<Value> {
    let body = json!({
        "comm": { "ct": "19", "cv": "1859", "uin": "0" },
        "req": {
            "module": "music.pf_song_detail_svr",
            "method": "get_song_detail_yqq",
            "param": { "song_type": 0, "song_mid": songmid },
        },
    });
    let resp = post_json(MUSICU, &body, &[("User-Agent", UA_IE9)]).await?;
    if !code_ok(&resp) || !code_ok(&resp["req"]) {
        bail!("tx song detail failed for {songmid}");
    }
    Ok(resp["req"]["data"].clone())
}

/// First `content[0].value` of an `info` block entry (`company` / `genre` / `lan` / `intro` / `pub_time`).
fn info_value(data: &Value, key: &str) -> Option<String> {
    data["info"][key]["content"]
        .as_array()?
        .first()
        .map(|c| c.s("value"))
        .filter(|v| !v.is_empty())
}

/// 下载封标签前补一次详情：BPM / 曲目号 / 碟号 / 发行日期 / 流派 / 语种 / 唱片公司 / 简介 / ReplayGain。
pub async fn meta(info: &MusicInfo) -> Result<Option<MusicMeta>> {
    let mid = info.meta.song_id.clone();
    if mid.is_empty() {
        return Ok(None);
    }
    let data = song_detail_data(&mid).await?;
    let ti = &data["track_info"];
    let mut m = MusicMeta::default();
    m.track = Some(ti.u("index_album")).filter(|v| *v > 0).map(|v| v as u32);
    // index_cd 是 0 基（单碟专辑为 0），写标签用 1 基
    m.disc = ti["index_cd"].as_u64().map(|v| (v + 1) as u32);
    m.bpm = Some(ti.u("bpm")).filter(|v| *v > 0).map(|v| v as u32);
    m.date = Some(ti.s("time_public")).filter(|s| !s.is_empty()).or_else(|| info_value(&data, "pub_time"));
    m.genre = info_value(&data, "genre");
    m.language = info_value(&data, "lan");
    m.label = info_value(&data, "company");
    m.comment = info_value(&data, "intro");
    m.subtitle = Some(ti.s("subtitle"))
        .filter(|s| !s.is_empty())
        .or_else(|| Some(data["extras"].s("transname")).filter(|s| !s.is_empty()));
    // `volume` 就是 ReplayGain：gain 单位 dB，peak 是 0~1 的采样峰值
    let gain = ti["volume"]["gain"].as_f64().filter(|v| v.is_finite() && *v != 0.0);
    let peak = ti["volume"]["peak"].as_f64().filter(|v| v.is_finite() && *v > 0.0);
    if gain.is_some() || peak.is_some() {
        let album = ti["album"].s("name");
        m.album_name = if m.album_name.is_empty() { album } else { m.album_name.clone() };
        m.gain_db = gain;
        m.peak = peak;
    }
    Ok(Some(m))
}

// ---------------------------------------------------------------- search

fn search_id() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    let guid: String = (0..32).map(|_| format!("{:X}", rng.gen_range(0..16u8))).collect();
    format!("{guid}{:05}", rng.gen_range(0..100_000u32))
}

/// Android 客户端的搜索请求体。**必须用 Mobile 版**：Desktop 版回的
/// `body.song.list[]` 里没有 `vs` / `size_new`，母带与全景声根本无从判断。
/// `comm` 那套设备字段照抄 CY `tx_sdk.dart::_doSearchRequest`。
fn mobile_search_body(keyword: &str, page: u32, limit: u32) -> Value {
    json!({
        "comm": {
            "ct": "11", "cv": "14090508", "v": "14090508", "tmeAppID": "qqmusic",
            "phonetype": "EBG-AN10", "deviceScore": "553.47", "devicelevel": "50",
            "newdevicelevel": "20", "rom": "HuaWei/EMOTION/EmotionUI_14.2.0", "os_ver": "12",
            "OpenUDID": "0", "OpenUDID2": "0", "QIMEI36": "0", "udid": "0", "chid": "0",
            "aid": "0", "oaid": "0", "taid": "0", "tid": "0", "wid": "0", "uid": "0", "sid": "0",
            "modeSwitch": "6", "teenMode": "0", "ui_mode": "2", "nettype": "1020", "v4ip": "",
        },
        "req": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicMobile",
            "param": {
                "search_type": 0, "searchid": search_id(), "query": keyword,
                "page_num": page, "num_per_page": limit,
                "highlight": 0, "nqc_flag": 0, "multi_zhida": 0,
                "cat": 2, "grp": 1, "sin": 0, "sem": 0,
            },
        },
    })
}

/// Catalogue search — artists / albums / playlists.
///
/// `DoSearchForQQMusicDesktop` returns every category in one payload; what
/// changes is `search_type` (1 singer / 2 album / 3 playlist). Verified against
/// the live endpoint: `musicu.fcg` accepts this module without a signature.
pub async fn search_catalog(keyword: &str, kind: &str, page: u32, limit: u32) -> Result<CatalogResult> {
    let stype = match kind {
        "artist" => 1,
        "album" => 2,
        "playlist" => 3,
        other => bail!("tx catalogue: unknown kind `{other}`"),
    };
    let page = page.max(1);
    let limit = limit.clamp(1, 100);
    let data = json!({
        "comm": {
            "_channelid": "0", "_os_version": "6.2.9200-2", "ct": "19", "cv": "2151",
            "guid": "1F70E520B2EAA7D25E11760783C53CA9", "patch": "118",
            "psrf_access_token_expiresAt": 0, "psrf_qqaccess_token": "", "psrf_qqopenid": "",
            "psrf_qqunionid": "", "tmeAppID": "qqmusic", "tmeLoginType": 0, "uin": "0",
            "wid": "7223299733393904640",
        },
        "music.search.SearchCgiService": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "grp": 1, "num_per_page": limit, "page_num": page, "query": keyword,
                "remoteplace": "txt.newclient.top", "search_type": stype, "searchid": search_id(),
            },
        },
    });
    let body = post_json(
        MUSICU,
        &data,
        &[("User-Agent", "Mozilla/5.0"), ("Referer", "https://y.qq.com/portal/player.html")],
    )
    .await
    .context("tx catalogue")?;
    let req = &body["music.search.SearchCgiService"];
    if !code_ok(&body) || !code_ok(req) {
        bail!("tx catalogue: code {} / {}", body["code"], req["code"]);
    }
    let d = &req["data"];
    let (rows, key) = match stype {
        1 => (&d["body"]["singer"]["list"], "singer"),
        2 => (&d["body"]["album"]["list"], "album"),
        _ => (&d["body"]["songlist"]["list"], "songlist"),
    };
    let mut list = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let (id, name, creator, cover, count) = match key {
            "singer" => (
                row.s("singerMID"),
                row.s("singerName"),
                String::new(),
                row.s("singerPic"),
                row.u("songNum"),
            ),
            "album" => (
                row.s("albumMID"),
                row.s("albumName"),
                row.s("singerName"),
                row.s("albumPic"),
                row.u("song_count"),
            ),
            _ => (
                row.s("dissid"),
                row.s("dissname"),
                row["creator"].s("name"),
                row.s("imgurl"),
                row.u("song_count"),
            ),
        };
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let cover = cover.replacen("http://", "https://", 1);
        let mut parts: Vec<String> = Vec::new();
        if !creator.is_empty() {
            parts.push(creator.clone());
        }
        if count > 0 {
            parts.push(format!("{count} 首"));
        }
        if key == "album" {
            let date = row.s("publicTime");
            if !date.is_empty() {
                parts.push(date);
            }
        }
        list.push(CatalogItem {
            id,
            name,
            kind: kind.into(),
            source: SOURCE.into(),
            cover: cover.starts_with("https").then_some(cover),
            creator: (!creator.is_empty()).then_some(creator),
            count: (count > 0).then_some(count),
            subtitle: parts.join(" · "),
        });
    }
    let total = d["meta"].u("sum").max(d["meta"].u("estimate_sum"));
    Ok(CatalogResult { all_page: (total as f64 / limit as f64).ceil() as u32, list, total })
}

/// Song search. `page` starts at 1.
pub async fn search(keyword: &str, page: u32, limit: u32) -> Result<SearchResult> {
    let page = page.max(1);
    let limit = if limit == 0 { 50 } else { limit };
    let mut last_err = anyhow!("tx search failed");
    for _ in 0..4 {
        let data = mobile_search_body(keyword, page, limit);
        let body = match signed_request(&data).await {
            Ok(b) => b,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let req = &body["req"];
        if !code_ok(&body) || !code_ok(req) {
            last_err = anyhow!("tx search: code {} / {}", body["code"], req["code"]);
            continue;
        }
        let d = &req["data"];
        let total = d["meta"].u("sum");
        return Ok(SearchResult {
            list: to_music_list(&d["body"]["item_song"]),
            all_page: total.div_ceil(limit as u64) as u32,
            total,
            limit,
            source: SOURCE.into(),
        });
    }
    Err(last_err)
}

/// Search box suggestions.
pub async fn tip_search(keyword: &str) -> Result<Vec<String>> {
    let url = format!(
        "https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg?is_xml=0&format=json&key={}&loginUin=0&hostUin=0&format=json&inCharset=utf8&outCharset=utf-8&notice=0&platform=yqq&needNewCode=0",
        urlencoding::encode(keyword)
    );
    let body = get_json(&url, &[("Referer", "https://y.qq.com/portal/player.html")]).await?;
    if !code_ok(&body) {
        bail!("tx tip search failed: code {}", body["code"]);
    }
    Ok(body["data"]["song"]["itemlist"]
        .as_array()
        .map(|a| a.iter().map(|i| format!("{} - {}", i.s("name"), i.s("singer"))).collect())
        .unwrap_or_default())
}

/// Hot search keywords.
pub async fn hot_search() -> Result<Vec<String>> {
    let body = json!({
        "comm": {
            "ct": "19", "cv": "1803", "guid": "0", "patch": "118", "psrf_access_token_expiresAt": 0,
            "psrf_qqaccess_token": "", "psrf_qqopenid": "", "psrf_qqunionid": "",
            "tmeAppID": "qqmusic", "tmeLoginType": 0, "uin": "0", "wid": "0",
        },
        "hotkey": {
            "method": "GetHotkeyForQQMusicPC",
            "module": "tencent_musicsoso_hotkey.HotkeyService",
            "param": { "search_id": "", "uin": 0 },
        },
    });
    let resp = post_json(MUSICU, &body, &[("Referer", "https://y.qq.com/portal/player.html")]).await?;
    if !code_ok(&resp) {
        bail!("tx hot search failed: code {}", resp["code"]);
    }
    Ok(resp["hotkey"]["data"]["vec_hotkey"]
        .as_array()
        .map(|a| a.iter().map(|i| i.s("query")).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default())
}

// ---------------------------------------------------------------- lyric & pic

static SONG_IDS: Lazy<Mutex<HashMap<String, i64>>> = Lazy::new(Default::default);

async fn song_id(info: &MusicInfo) -> Result<i64> {
    if let Some(id) = info.meta.tx_id.filter(|&id| id > 0) {
        return Ok(id);
    }
    let mid = &info.meta.song_id;
    if let Some(id) = SONG_IDS.lock().ok().and_then(|m| m.get(mid).copied()) {
        return Ok(id);
    }
    let id = song_detail(mid).await?["id"].as_i64().context("tx: song detail has no id")?;
    if let Ok(mut m) = SONG_IDS.lock() {
        m.insert(mid.clone(), id);
    }
    Ok(id)
}

/// Lyrics for a song from this platform.
pub async fn lyric(info: &MusicInfo) -> Result<LyricInfo> {
    let id = song_id(info).await.context("tx lyric: songId")?;
    let body = json!({
        "comm": { "ct": "19", "cv": "1859", "uin": "0" },
        "req": {
            "method": "GetPlayLyricInfo",
            "module": "music.musichallSong.PlayLyricInfo",
            "param": {
                "format": "json", "crypt": 1, "ct": 19, "cv": 1873, "interval": 0, "lrc_t": 0,
                "qrc": 1, "qrc_t": 0, "roma": 1, "roma_t": 0, "songID": id, "trans": 1, "trans_t": 0, "type": -1,
            },
        },
    });
    let hdrs = [
        ("referer", "https://y.qq.com"),
        ("user-agent", "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/86.0.4240.198 Safari/537.36"),
    ];
    let mut last_err = anyhow!("tx lyric failed");
    for _ in 0..3 {
        let resp = match post_json(MUSICU, &body, &hdrs).await {
            Ok(r) => r,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        if !code_ok(&resp) || !code_ok(&resp["req"]) {
            last_err = anyhow!("tx lyric: code {} / {}", resp["code"], resp["req"]["code"]);
            continue;
        }
        let d = &resp["req"]["data"];
        let (lrc, tlrc, rlrc) = (decode_qrc(&d.s("lyric")), decode_qrc(&d.s("trans")), decode_qrc(&d.s("roma")));
        // Instrumentals come back with an empty `lyric`, as in LX.
        return Ok(lyric::parse(&lrc, &tlrc, &rlrc));
    }
    Err(last_err)
}

/// Cover URL when `info.meta.pic_url` is empty: album cover, else first singer's photo.
pub async fn pic(info: &MusicInfo) -> Result<Option<String>> {
    if let Some(url) = info.meta.pic_url.as_ref().filter(|u| !u.is_empty()) {
        return Ok(Some(url.clone()));
    }
    let mid = info.meta.album_mid.as_ref().or(info.meta.album_id.as_ref()).filter(|m| !m.is_empty() && *m != "空");
    if let Some(mid) = mid {
        return Ok(Some(album_pic(mid)));
    }
    let track = song_detail(&info.meta.song_id).await.context("tx pic")?;
    Ok(to_music_info(&track).and_then(|m| m.meta.pic_url))
}

// ---------------------------------------------------------------- leaderboards

const BOARDS: [(&str, &str); 25] = [
    ("4", "流行指数榜"), ("26", "热歌榜"), ("27", "新歌榜"), ("62", "飙升榜"), ("58", "说唱榜"),
    ("57", "喜力电音榜"), ("28", "网络歌曲榜"), ("5", "内地榜"), ("3", "欧美榜"), ("59", "香港地区榜"),
    ("16", "韩国榜"), ("60", "抖快榜"), ("29", "影视金曲榜"), ("17", "日本榜"), ("52", "腾讯音乐人原创榜"),
    ("36", "K歌金曲榜"), ("61", "台湾地区榜"), ("63", "DJ舞曲榜"), ("64", "综艺新歌榜"), ("65", "国风热歌榜"),
    ("67", "听歌识曲榜"), ("72", "动漫音乐榜"), ("73", "游戏音乐榜"), ("75", "有声榜"), ("131", "校园音乐人排行榜"),
];

/// bangid -> current period (e.g. "2026-12-01" or "2026_48").
static PERIODS: Lazy<Mutex<HashMap<String, String>>> = Lazy::new(Default::default);

fn https(url: &str) -> String {
    url.strip_prefix("http://").map(|r| format!("https://{r}")).unwrap_or_else(|| url.to_string())
}

/// One `GetAll` call gives every chart's cover and period.
async fn board_meta() -> Result<HashMap<String, String>> {
    let body = json!({
        "comm": { "ct": 20, "cv": 1859, "uin": 0 },
        "toplist": { "module": "musicToplist.ToplistInfoServer", "method": "GetAll", "param": {} },
    });
    let resp = post_json(MUSICU, &body, &[("User-Agent", UA_IE9)]).await?;
    if !code_ok(&resp) {
        bail!("tx toplist GetAll failed");
    }
    let mut pics = HashMap::new();
    let mut periods = PERIODS.lock().map_err(|_| anyhow!("periods lock"))?;
    for group in resp["toplist"]["data"]["group"].as_array().into_iter().flatten() {
        for t in group["toplist"].as_array().into_iter().flatten() {
            let id = t.s("topId");
            let period = t.s("period");
            if !period.is_empty() {
                periods.insert(id.clone(), period);
            }
            let pic = t.s("frontPicUrl");
            if !pic.is_empty() {
                pics.insert(id, https(&pic));
            }
        }
    }
    Ok(pics)
}

/// All charts of this platform.
pub async fn leaderboards() -> Result<Vec<BoardItem>> {
    // Covers are a bonus: never let them slow down or fail the chart list.
    let pics = lx_core::tokio::time::timeout(std::time::Duration::from_secs(5), board_meta())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    Ok(BOARDS
        .iter()
        .map(|&(id, name)| BoardItem {
            id: format!("tx__{id}"),
            name: name.into(),
            bangid: id.into(),
            pic: pics.get(id).cloned(),
        })
        .collect())
}

/// Scrapes chart periods from the PC top page (LX `getPeriods`).
async fn load_periods_from_html() -> Result<()> {
    static RE: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r#"data-listname="(.+?)" data-tid=".*?/(.+?)" data-date="(.+?)" .+?</i>"#).expect("regex")
    });
    let html = get_text("https://c.y.qq.com/node/pc/wk_v15/top.html", &[]).await?;
    let mut periods = PERIODS.lock().map_err(|_| anyhow!("periods lock"))?;
    for c in RE.captures_iter(&html) {
        periods.insert(c[2].to_string(), c[3].to_string());
    }
    Ok(())
}

fn cached_period(bangid: &str) -> Option<String> {
    PERIODS.lock().ok()?.get(bangid).cloned()
}

/// Songs of one chart. `page` starts at 1. The whole chart (≤300) comes on page 1.
pub async fn leaderboard_list(bangid: &str, page: u32) -> Result<BoardListResult> {
    let bangid = bangid.trim_start_matches("tx__");
    let topid: i64 = bangid.parse().with_context(|| format!("tx: bad bangid {bangid}"))?;
    let page = page.max(1);
    if page > 1 {
        return Ok(BoardListResult { list: vec![], total: 0, limit: BOARD_LIMIT, page, source: SOURCE.into() });
    }
    let period = match cached_period(bangid) {
        Some(p) => p,
        None => {
            if load_periods_from_html().await.is_err() {
                let _ = board_meta().await;
            }
            // An empty period makes the server use the latest one.
            cached_period(bangid).unwrap_or_default()
        }
    };
    let body = json!({
        "toplist": {
            "module": "musicToplist.ToplistInfoServer",
            "method": "GetDetail",
            "param": { "topid": topid, "num": BOARD_LIMIT, "period": period },
        },
        "comm": { "uin": 0, "format": "json", "ct": 20, "cv": 1859 },
    });
    let mut last_err = anyhow!("tx leaderboard failed");
    for _ in 0..3 {
        match post_json(MUSICU, &body, &[("User-Agent", UA_IE9)]).await {
            Ok(resp) if code_ok(&resp) && code_ok(&resp["toplist"]) => {
                let list = to_music_list(&resp["toplist"]["data"]["songInfoList"]);
                return Ok(BoardListResult {
                    total: list.len() as u64,
                    list,
                    limit: BOARD_LIMIT,
                    page: 1,
                    source: SOURCE.into(),
                });
            }
            Ok(resp) => last_err = anyhow!("tx leaderboard {bangid}: code {}", resp["code"]),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

// ---------------------------------------------------------------- playlists

/// Sort options of the playlist square. As in LX, with no tag selected
/// 最热/最新 load category 3 / 2; with a tag the sort is ignored.
pub fn songlist_sorts() -> Vec<SongListSort> {
    [("-1", "推荐"), ("3", "最热"), ("2", "最新")]
        .into_iter()
        .map(|(id, name)| SongListSort { id: id.into(), name: name.into() })
        .collect()
}

fn tag(id: String, name: String) -> Tag {
    Tag { id, name }
}

async fn hot_tags() -> Result<Vec<Tag>> {
    static RE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"class="c_bg_link js_tag_item" data-id="(\w+)">(.+?)</a>"#).expect("regex"));
    let html = get_text("https://c.y.qq.com/node/pc/wk_v15/category_playlist.html", &[]).await?;
    Ok(RE.captures_iter(&html).map(|c| tag(c[1].to_string(), decode_name(&c[2]))).collect())
}

/// Tag groups of the playlist square.
pub async fn songlist_tags() -> Result<TagsResult> {
    let data = json!({
        "tags": { "method": "get_all_categories", "param": { "qq": "" }, "module": "playlist.PlaylistAllCategoriesServer" },
    });
    let (resp, hot) = futures::join!(musicu_get(&data), hot_tags());
    let resp = resp.context("tx songlist tags")?;
    let tags = resp["tags"]["data"]["v_group"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| TagGroup {
            name: g.s("group_name"),
            list: g["v_item"].as_array().into_iter().flatten().map(|i| tag(i.s("id"), i.s("name"))).collect(),
        })
        .collect();
    Ok(TagsResult { hot_tag: hot.unwrap_or_default(), tags, source: SOURCE.into() })
}

fn desc_text(s: &str) -> Option<String> {
    let d = decode_name(s).replace("<br>", "\n");
    (!d.trim().is_empty()).then_some(d)
}

fn cover_url(cover: &Value) -> String {
    let u = cover.s("medium_url");
    if u.is_empty() { cover.s("default_url") } else { u }
}

fn date_ymd(secs: i64) -> Option<String> {
    use chrono::TimeZone;
    if secs <= 0 {
        return None;
    }
    let d = chrono::Local.timestamp_opt(secs, 0).single()?;
    Some(d.format("%Y-%m-%d").to_string())
}

async fn recommend_list(page: u32) -> Result<SongListPage> {
    let data = json!({
        "comm": { "cv": 1602, "ct": 20 },
        "playlist": {
            "module": "music.playlist.PlaylistSquare",
            "method": "GetRecommendWhole",
            "param": { "IsReqFeed": true, "FeedReq": { "From": (page - 1) * LIST_LIMIT, "Size": LIST_LIMIT } },
        },
    });
    let resp = musicu_get(&data).await.context("tx recommend playlists")?;
    let feed = &resp["playlist"]["data"]["FeedRsp"];
    let list = feed["List"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let b = &p["Playlist"]["basic"];
            SongListItem {
                id: b.s("tid"),
                name: decode_name(&b.s("title")),
                img: cover_url(&b["cover"]),
                author: decode_name(&b["creator"].s("nick")),
                play_count: format_play_count(b.u("play_cnt")),
                desc: desc_text(&b.s("desc")),
                total: Some(b.u("song_cnt")),
                time: date_ymd(b.u("modify_time") as i64),
                source: SOURCE.into(),
            }
        })
        .collect();
    Ok(SongListPage { list, total: feed.u("FromLimit"), page, limit: LIST_LIMIT, source: SOURCE.into() })
}

/// Playlist cards. Empty `tag_id` means all. `page` starts at 1.
pub async fn songlist_list(sort_id: &str, tag_id: &str, page: u32) -> Result<SongListPage> {
    let page = page.max(1);
    let category = if tag_id.is_empty() {
        if sort_id == "-1" {
            return recommend_list(page).await;
        }
        sort_id
    } else {
        tag_id
    };
    let id: i64 = category.parse().with_context(|| format!("tx: bad playlist category {category}"))?;
    let data = json!({
        "comm": { "cv": 1602, "ct": 20 },
        "playlist": {
            "method": "get_category_content",
            "param": { "titleid": id, "caller": "0", "category_id": id, "size": LIST_LIMIT, "page": page - 1, "use_page": 1 },
            "module": "playlist.PlayListCategoryServer",
        },
    });
    let resp = musicu_get(&data).await.with_context(|| format!("tx playlists of category {id}"))?;
    let content = &resp["playlist"]["data"]["content"];
    let list = content["v_item"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            let b = &i["basic"];
            SongListItem {
                id: b.s("tid"),
                name: decode_name(&b.s("title")),
                img: cover_url(&b["cover"]),
                author: decode_name(&b["creator"].s("nick")),
                play_count: format_play_count(b.u("play_cnt")),
                desc: desc_text(&b.s("desc")),
                total: None,
                time: None,
                source: SOURCE.into(),
            }
        })
        .collect();
    Ok(SongListPage { list, total: content.u("total_cnt"), page, limit: LIST_LIMIT, source: SOURCE.into() })
}

/// Accepts a bare id or a share link (`/playlist/123`, `...?id=123`, short links).
async fn playlist_id(id: &str) -> Result<String> {
    static LINK: Lazy<Regex> = Lazy::new(|| Regex::new(r"/playlist/(\d+)").expect("regex"));
    static LINK2: Lazy<Regex> = Lazy::new(|| Regex::new(r"[?&]id=(\d+)").expect("regex"));
    let id = id.trim();
    if !id.contains(['?', '&', ':', '/']) {
        return Ok(id.to_string());
    }
    let mut link = id.to_string();
    if !LINK.is_match(&link) && !LINK2.is_match(&link) {
        // Short link: follow redirects and read the final URL.
        let resp = client().get(id).send().await.with_context(|| format!("tx: resolve {id}"))?;
        link = resp.url().to_string();
    }
    LINK.captures(&link)
        .or_else(|| LINK2.captures(&link))
        .map(|c| c[1].to_string())
        .with_context(|| format!("tx: no playlist id in {link}"))
}

/// Fallback detail API (LX `getListDetail2`).
async fn songlist_detail2(id: &str) -> Result<SongListDetail> {
    let disstid: i64 = id.parse().with_context(|| format!("tx: bad playlist id {id}"))?;
    let body = json!({
        "comm": {
            "cv": 4747474, "ct": 24, "format": "json", "inCharset": "utf-8", "outCharset": "utf-8",
            "platform": "yqq.json", "needNewCode": 1, "uin": 0,
        },
        "req_1": {
            "module": "music.srfDissInfo.aiDissInfo",
            "method": "uniform_get_Dissinfo",
            "param": {
                "disstid": disstid, "userinfo": 1, "tag": 1, "orderlist": 1, "song_begin": 0,
                "song_num": 100000, "onlysonglist": 0, "enc_host_uin": "",
            },
        },
    });
    let referer = format!("https://y.qq.com/n/yqq/playsquare/{id}.html");
    let resp = post_json(MUSICU, &body, &[("Origin", "https://y.qq.com"), ("Referer", &referer)]).await?;
    if !code_ok(&resp) || !code_ok(&resp["req_1"]) {
        bail!("tx playlist {id}: code {} / {}", resp["code"], resp["req_1"]["code"]);
    }
    let d = &resp["req_1"]["data"];
    let dir = &d["dirinfo"];
    let list = to_music_list(&d["songlist"]);
    Ok(SongListDetail {
        page: 1,
        limit: list.len() as u32 + 1,
        total: d.u("total_song_num").max(list.len() as u64),
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name: dir.s("title"),
            img: dir.s("picurl"),
            desc: desc_text(&dir.s("desc")),
            author: dir.s("host_nick"),
            play_count: format_play_count(dir.u("listennum")),
        },
    })
}

/// Playlist detail with its songs. `id` is the playlist id as returned in `SongListItem.id`
/// (share links are accepted too). All songs come on page 1.
pub async fn songlist_detail(id: &str, page: u32) -> Result<SongListDetail> {
    let id = playlist_id(id).await?;
    let mut detail = songlist_detail1(&id).await;
    if detail.is_err() {
        detail = songlist_detail2(&id).await;
    }
    let mut detail = detail?;
    if page > 1 {
        detail.list.clear();
        detail.page = page;
    }
    Ok(detail)
}

async fn songlist_detail1(id: &str) -> Result<SongListDetail> {
    let url = format!(
        "https://c.y.qq.com/qzone/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg?type=1&json=1&utf8=1&onlysong=0&new_format=1&disstid={id}&loginUin=0&hostUin=0&format=json&inCharset=utf8&outCharset=utf-8&notice=0&platform=yqq.json&needNewCode=0"
    );
    let referer = format!("https://y.qq.com/n/yqq/playsquare/{id}.html");
    let body = get_json(&url, &[("Origin", "https://y.qq.com"), ("Referer", &referer)]).await?;
    let cd = &body["cdlist"][0];
    if !code_ok(&body) || body.u("subcode") != 0 || !cd.is_object() {
        bail!("tx playlist {id}: code {} / {}", body["code"], body["subcode"]);
    }
    let list = to_music_list(&cd["songlist"]);
    Ok(SongListDetail {
        page: 1,
        limit: list.len() as u32 + 1,
        total: list.len() as u64,
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name: cd.s("dissname"),
            img: cd.s("logo"),
            desc: desc_text(&cd.s("desc")),
            author: cd.s("nickname"),
            play_count: format_play_count(cd.u("visitnum")),
        },
    })
}

// ---------------------------------------------------------------- album / artist detail

/// Album detail by real `albummid` (the id `search_catalog` returns).
pub async fn album_detail(id: &str, _page: u32) -> Result<SongListDetail> {
    let url = format!(
        "https://c.y.qq.com/v8/fcg-bin/fcg_v8_album_info_cp.fcg?albummid={}&format=json",
        urlencoding::encode(id)
    );
    let body = get_json(&url, &[("Origin", "https://y.qq.com"), ("Referer", "https://y.qq.com/")])
        .await
        .context("tx album detail")?;
    if !code_ok(&body) {
        bail!("tx album {id}: code {}", body["code"]);
    }
    let data = &body["data"];
    let album_name = data.s("name");
    let singer = data.s("singername");
    let list: Vec<MusicInfo> = data["list"]
        .as_array()
        .map(|a| a.iter().filter_map(|i| album_track_to_info(i, id, &album_name, &singer)).collect())
        .unwrap_or_default();
    Ok(SongListDetail {
        page: 1,
        limit: list.len() as u32 + 1,
        total: list.len() as u64,
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name: album_name,
            img: album_pic(id),
            desc: None,
            author: singer,
            play_count: String::new(),
        },
    })
}

/// Artist songs by real `singermid`, 100 per page. The caller supplies the name.
pub async fn artist_detail(id: &str, page: u32) -> Result<SongListDetail> {
    let page = page.max(1);
    let data = json!({
        "comm": { "ct": 24, "cv": 0 },
        "req": {
            "module": "musichall.song_list_server",
            "method": "GetSingerSongList",
            "param": { "singerMid": id, "begin": (page - 1) * 100, "num": 100, "order": 1 },
        },
    });
    let resp = musicu_get(&data).await.context("tx artist songs")?;
    let d = &resp["req"]["data"];
    let list: Vec<MusicInfo> = d["songList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| to_music_info(&i["songInfo"]))
        .collect();
    let total = d.u("totalNum");
    Ok(SongListDetail {
        page,
        limit: list.len() as u32 + 1,
        total,
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name: String::new(),
            img: singer_pic(id),
            desc: None,
            author: String::new(),
            play_count: String::new(),
        },
    })
}

// ---------------------------------------------------------------- covers

/// Rewrites a cover URL from this platform's CDN to about `px`×`px` when the CDN
/// supports sizing (the UI asks for ~600 px artwork); otherwise returns it unchanged.
///
/// - `y.gtimg.cn/.../T002R300x300M000…` (album) and `T001` (singer): 150/300/500/800 exist.
/// - `qpic.y.qq.com/music_cover/…/300?n=1` (playlists): 150/300/600.
/// - `music-file.y.qq.com/…?imageView2/4/w/300/h/300` (playlists): any size.
/// - `T003` chart covers only exist at 300, so they are left alone.
pub fn resize_pic(url: &str, px: u32) -> String {
    static GTIMG: Lazy<Regex> = Lazy::new(|| Regex::new(r"(T00[12]R)\d+x\d+(M)").expect("regex"));
    static QPIC: Lazy<Regex> = Lazy::new(|| Regex::new(r"(/music_cover/[^/?]+/)\d+(\?|$)").expect("regex"));
    static IMAGE_VIEW: Lazy<Regex> = Lazy::new(|| Regex::new(r"(imageView2/\d+/w/)\d+(/h/)\d+").expect("regex"));
    let snap = |sizes: &[u32]| sizes.iter().copied().find(|&s| s >= px).unwrap_or(sizes[sizes.len() - 1]);
    if GTIMG.is_match(url) {
        let s = snap(&[150, 300, 500, 800]);
        return GTIMG.replace(url, format!("${{1}}{s}x{s}${{2}}")).into_owned();
    }
    if QPIC.is_match(url) {
        let s = snap(&[150, 300, 600]);
        return QPIC.replace(url, format!("${{1}}{s}${{2}}")).into_owned();
    }
    if IMAGE_VIEW.is_match(url) {
        return IMAGE_VIEW.replace(url, format!("${{1}}{px}${{2}}{px}")).into_owned();
    }
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 搜索从 Desktop 换成 Mobile 后，`vs` / `size_new` 才在，母带与全景声
    /// 靠这两个数组定位。数值取自 2026-12 真实响应（《晴天》）。
    #[test]
    fn parses_master_and_atmos_from_size_new() {
        let item: Value = serde_json::from_str(
            r#"{"id":97773,"mid":"0039MnYb0qxYhV","title":"晴天","interval":269,
                "singer":[{"mid":"0025NhlN2yWrP4","name":"周杰伦"}],
                "album":{"mid":"000MkMni19ClKG","name":"叶惠美"},
                "vs":["064YyRNb0gDV4P","","","001diEF43yBtZk","001MvKtb0pqYPR",""],
                "file":{"media_mid":"003Qui1q2u1Zho","size_128mp3":4317292,"size_320mp3":10792943,
                        "size_flac":55397039,"size_hires":0,
                        "size_new":[186980254,31168013,80437198,10331568]}}"#,
        )
        .unwrap();
        let m = to_music_info(&item).expect("song");
        let tys: Vec<&str> = m.meta.qualitys.iter().map(|q| q.ty.as_str()).collect();
        assert_eq!(tys, ["128k", "320k", "flac", "master", "atmos", "atmos_plus"]);
        // 母带取 vs[3] 作该档媒体 mid，size 是真实大小
        assert_eq!(m.meta._qualitys["master"].hash.as_deref(), Some("001diEF43yBtZk"));
        assert_eq!(m.meta._qualitys["master"].size.as_deref(), Some("178.32MB"));
        // 没有 vs 档位时不能凭空造母带
        let plain: Value = serde_json::from_str(
            r#"{"id":1,"mid":"m","title":"t","singer":[],"album":{"mid":"a","name":"al"},
                "file":{"media_mid":"mm","size_128mp3":100}}"#,
        )
        .unwrap();
        let p = to_music_info(&plain).expect("plain");
        assert_eq!(p.meta.qualitys.len(), 1);
    }

    #[test]
    fn sign_shape() {
        let s = zzc_sign("{\"a\":1}");
        assert!(s.starts_with("zzc") && s.len() > 30 && s == s.to_lowercase());
    }

    #[test]
    fn resize() {
        let a = "https://y.gtimg.cn/music/photo_new/T002R300x300M000002NxiF00T5YRT_1.jpg";
        assert_eq!(resize_pic(a, 600), "https://y.gtimg.cn/music/photo_new/T002R800x800M000002NxiF00T5YRT_1.jpg");
        assert_eq!(resize_pic(a, 400), a.replace("300x300", "500x500"));
        let q = "http://qpic.y.qq.com/music_cover/abc/300?n=1";
        assert_eq!(resize_pic(q, 600), "http://qpic.y.qq.com/music_cover/abc/600?n=1");
        let m = "https://music-file.y.qq.com/songlist/u/x/y.jpg?imageView2/4/w/300/h/300";
        assert_eq!(resize_pic(m, 640), "https://music-file.y.qq.com/songlist/u/x/y.jpg?imageView2/4/w/640/h/640");
        let t3 = "https://y.gtimg.cn/music/photo_new/T003R300x300M000001EA08Y20uQlm.jpg";
        assert_eq!(resize_pic(t3, 600), t3);
        assert_eq!(resize_pic("https://example.com/a.jpg", 600), "https://example.com/a.jpg");
    }
}
