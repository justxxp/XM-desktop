//! Playlist square (`kg/songList.js`): sorts, tags, cards and playlist detail.

use crate::{cover, ordered_entries, retry, song, Quality, RawSong};
use futures::future::try_join_all;
use lx_core::http::{get_text, parse_json_loose, post_json, ValueExt};
use lx_core::regex::Regex;
use lx_core::util::{decode_name, format_play_count, now_ms};
use lx_core::*;
use std::collections::HashSet;
use std::sync::LazyLock;

const SPECIAL: &str = "http://www2.kugou.kugou.com/yueku/v9/special";

static LIST_DATA_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"global\.data = (\[.+\]);").expect("regex"));
static LIST_INFO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"global = \{[\s\S]+?name: "(.+)"[\s\S]+?pic: "(.+)"[\s\S]+?\};"#).expect("regex"));
static DETAIL_LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^.+/(\d+)\.html(?:\?.*|&.*$|#.*$|$)").expect("regex"));

pub fn sorts() -> Vec<SongListSort> {
    [("5", "推荐"), ("6", "最热"), ("7", "最新"), ("3", "热藏"), ("8", "飙升")]
        .into_iter()
        .map(|(id, name)| SongListSort { id: id.into(), name: name.into() })
        .collect()
}

fn info_url(tag_id: &str) -> String {
    if tag_id.is_empty() {
        format!("{SPECIAL}/getSpecial?is_smarty=1&")
    } else {
        format!("{SPECIAL}/getSpecial?is_smarty=1&cdn=cdn&t=5&c={tag_id}")
    }
}

/// GET `getSpecial`, insisting on `status == 1`. Returns the raw text too (for key order).
async fn get_special(url: &str) -> Result<(String, Value)> {
    retry(3, || async {
        let text = get_text(url, &[]).await?;
        let body = parse_json_loose(&text)?;
        if body.u("status") != 1 {
            bail!("kg getSpecial status {}", body.s("status"));
        }
        Ok((text, body))
    })
    .await
}

pub async fn tags() -> Result<TagsResult> {
    let (text, body) = get_special(&info_url("")).await.context("kg songlist tags")?;
    let data = &body["data"];
    let hot_tag = if data["hotTag"].u("status") == 1 {
        ordered_entries(&text, &["data", "hotTag", "data"], &data["hotTag"]["data"])
            .into_iter()
            .map(|(_, t)| Tag { id: t.s("special_id"), name: decode_name(&t.s("special_name")) })
            .collect()
    } else {
        vec![]
    };
    let tags = ordered_entries(&text, &["data", "tagids"], &data["tagids"])
        .into_iter()
        .map(|(name, group)| TagGroup {
            name,
            list: group["data"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| Tag { id: t.s("id"), name: decode_name(&t.s("name")) })
                .collect(),
        })
        .collect();
    Ok(TagsResult { hot_tag, tags, source: crate::SOURCE.into() })
}

fn filter_list(raw: &Value) -> Vec<SongListItem> {
    raw.as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let total_play = item.s("total_play_count");
            let time = [item.s("publish_time"), item.s("publishtime")].into_iter().find(|t| !t.is_empty());
            let img = [item.s("img"), item.s("imgurl")].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
            let total = item.u("songcount");
            SongListItem {
                id: format!("id_{}", item.s("specialid")),
                name: decode_name(&item.s("specialname")),
                img: cover(&img).unwrap_or_default(),
                author: decode_name(&item.s("nickname")),
                play_count: if total_play.is_empty() { format_play_count(item.u("play_count")) } else { total_play },
                desc: Some(decode_name(&item.s("intro"))).filter(|d| !d.is_empty()),
                total: (total > 0).then_some(total),
                time: time.map(|t| t.chars().take(10).collect()),
                source: crate::SOURCE.into(),
            }
        })
        .collect()
}

/// `everydayrec` recommendations LX prepends to page 1 of 推荐 / all tags.
async fn recommend() -> Result<Vec<SongListItem>> {
    let body = json!({
        "appid": 1001, "clienttime": 1566798337219u64, "clientver": 8275,
        "key": "f1f93580115bb106680d2375f8032d96", "mid": "21511157a05844bd085308bc76ef3343",
        "platform": "pc", "userid": "262643156", "return_min": 6, "return_max": 15,
    });
    let hdrs = [("User-Agent", "KuGou2012-8275-web_browser_event_handler")];
    let res = post_json("http://everydayrec.service.kugou.com/guess_special_recommend", &body, &hdrs).await?;
    if res.u("status") != 1 {
        bail!("kg recommend status {}", res.s("status"));
    }
    Ok(filter_list(&res["data"]["special_list"]))
}

pub async fn list(sort_id: &str, tag_id: &str, page: u32) -> Result<SongListPage> {
    let page = page.max(1);
    let list_url = format!("{SPECIAL}/getSpecial?is_ajax=1&cdn=cdn&t={sort_id}&c={tag_id}&p={page}");
    let info_url = info_url(tag_id);
    let with_rec = tag_id.is_empty() && page == 1 && sort_id == "5";
    let (cards, info, rec) = tokio::join!(get_special(&list_url), get_special(&info_url), async {
        if with_rec {
            recommend().await.unwrap_or_default()
        } else {
            vec![]
        }
    });
    let mut list = rec;
    list.extend(filter_list(&cards.context("kg songlist list")?.1["special_db"]));
    let params = &info.context("kg songlist info")?.1["data"]["params"];
    Ok(SongListPage {
        list,
        total: params.u("total"),
        page,
        limit: params.u("pagesize").max(1) as u32,
        source: crate::SOURCE.into(),
    })
}

/// Resolves `id_123`, a bare special id or a `.../special/single/123.html` link.
fn special_id(id: &str) -> Result<String> {
    let id = id.trim();
    if id.contains("special/single/") {
        if let Some(c) = DETAIL_LINK_RE.captures(id) {
            return Ok(c[1].to_string());
        }
    }
    let id = id.strip_prefix("id_").unwrap_or(id);
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(id.to_string());
    }
    bail!("kg songlist: unsupported playlist id {id:?} (share links / 酷狗码 not ported)")
}

pub async fn detail(id: &str, _page: u32) -> Result<SongListDetail> {
    let sid = special_id(id)?;
    let url = format!("{SPECIAL}/single/{sid}-5-9999.html");
    let html = retry(3, || async {
        let html = get_text(&url, &[]).await?;
        if !LIST_DATA_RE.is_match(&html) {
            bail!("kg songlist {sid}: no global.data in page");
        }
        Ok(html)
    })
    .await?;
    let raw: Value = LIST_DATA_RE
        .captures(&html)
        .map(|c| serde_json::from_str(&c[1]))
        .transpose()
        .context("kg songlist global.data")?
        .unwrap_or_default();
    let mut list = music_infos(&raw).await?;
    // 歌单这几档和搜索一样只有 128/320/flac/high，母带与全景声要补
    crate::privilege::enrich(&mut list).await;
    let (name, img) = LIST_INFO_RE
        .captures(&html)
        .map(|c| (decode_name(&c[1]), cover(&c[2]).unwrap_or_default()))
        .unwrap_or_default();
    Ok(SongListDetail {
        page: 1,
        limit: 10000,
        total: list.len() as u64,
        list,
        source: crate::SOURCE.into(),
        info: SongListInfo { name, img, desc: html_desc(&html), author: String::new(), play_count: String::new() },
    })
}

fn html_desc(html: &str) -> Option<String> {
    let prefix = r#"<div class="pc_specail_text pc_singer_tab_content" id="specailIntroduceWrap">"#;
    let rest = &html[html.find(prefix)? + prefix.len()..];
    Some(decode_name(&rest[..rest.find("</div>")?])).filter(|d| !d.trim().is_empty())
}

/// LX `getMusicInfos`: dedupe by hash, look up full song info 100 hashes per request.
async fn music_infos(raw: &Value) -> Result<Vec<MusicInfo>> {
    let mut seen = HashSet::new();
    let hashes: Vec<Value> = raw
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| i.s("hash"))
        .filter(|h| !h.is_empty() && seen.insert(h.clone()))
        .map(|h| json!({ "hash": h }))
        .collect();
    let batches = try_join_all(hashes.chunks(100).map(|chunk| {
        let body = json!({
            "area_code": "1", "show_privilege": 1, "show_album_info": "1", "is_publish": "",
            "appid": 1005, "clientver": 11451, "mid": "1", "dfid": "-",
            "clienttime": now_ms() as u64, "key": "OIlwieks28dk2k092lksi2UIkp",
            "fields": "album_info,author_name,audio_info,ori_audio_name,base,songname",
            "data": chunk,
        });
        retry(3, move || {
            let body = body.clone();
            async move {
                let hdrs = [
                    ("KG-THash", "13a3164"),
                    ("KG-RC", "1"),
                    ("KG-Fake", "0"),
                    ("KG-RF", "00869891"),
                    ("User-Agent", "Android712-AndroidPhone-11451-376-0-FeeCacheUpdate-wifi"),
                    ("x-router", "kmr.service.kugou.com"),
                ];
                let res = post_json("http://gateway.kugou.com/v2/album_audio/audio", &body, &hdrs).await?;
                if res.get("error_code").and_then(Value::as_i64) != Some(0) {
                    bail!("kg album_audio error {}", res.s("error_code"));
                }
                Ok(res["data"].as_array().cloned().unwrap_or_default())
            }
        })
    }))
    .await
    .context("kg songlist song info")?;

    let mut ids = HashSet::new();
    Ok(batches
        .iter()
        .flatten()
        .filter_map(|s| s.get(0).filter(|v| v.is_object()))
        .filter(|item| ids.insert(item["audio_info"].s("audio_id")))
        .map(|item| {
            let a = &item["audio_info"];
            let al = &item["album_info"];
            let q = |ty, size: &str, hash: &str| Quality(ty, a.u(size), a.s(hash));
            song(
                RawSong {
                    song_id: a.s("audio_id"),
                    hash: a.s("hash"),
                    name: item.s("songname"),
                    singer: item.s("author_name"),
                    album: al.s("album_name"),
                    album_id: al.s("album_id"),
                    album_audio_id: a.s("audio_group_id"),
                    secs: a.u("timelength") / 1000,
                    pic: cover(&al.s("sizable_cover")),
                },
                [
                    q("128k", "filesize", "hash"),
                    q("320k", "filesize_320", "hash_320"),
                    q("flac", "filesize_flac", "hash_flac"),
                    q("flac24bit", "filesize_high", "hash_high"),
                ],
            )
        })
        .collect())
}
