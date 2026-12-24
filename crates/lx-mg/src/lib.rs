//! 咪咕 Migu adapter. Ported from LX Music `src/renderer/utils/musicSdk/mg` (Apache-2.0).
//!
//! Every platform crate exposes exactly these functions; `lx-service` dispatches to them.
//!
//! Ids: `meta.song_id` is Migu's `songId` (as LX's `songmid`), `meta.copyright_id` the
//! `copyrightId` that custom sources use to fetch audio.

mod mrc;

use lx_core::http::{client, get_json, post_form, ValueExt};
use lx_core::regex::Regex;
use lx_core::util::{format_play_count, format_play_time, join_singers, md5_hex, now_ms, size_format};
use lx_core::*;
use std::collections::HashSet;
use std::sync::LazyLock;

pub const SOURCE: &str = "mg";

const OK: &str = "000000";
const UA_ANDROID: &str = "Mozilla/5.0 (Linux; U; Android 11.0.0; zh-cn; MI 11 Build/OPR1.170623.032) AppleWebKit/534.30 (KHTML, like Gecko) Version/4.0 Mobile Safari/534.30";
const UA_ANDROID_OLD: &str = "Mozilla/5.0 (Linux; Android 5.1.1; Nexus 6 Build/LYZ28E) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/59.0.3071.115 Mobile Safari/537.36";
const UA_IPHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 13_2_3 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/13.0.3 Mobile/15E148 Safari/604.1";
const APP_HEADERS: &[(&str, &str)] =
    &[("Referer", "https://app.c.nf.migu.cn/"), ("User-Agent", UA_ANDROID_OLD), ("channel", "0146921")];
const H5_HEADERS: &[(&str, &str)] = &[("User-Agent", UA_IPHONE), ("Referer", "https://m.music.migu.cn/")];
const IMG_HOST: &str = "https://d.musicapp.migu.cn";

const SEARCH_URL: &str = "https://jadeite.migu.cn/music_search/v3/search/searchAll?isCorrect=0&isCopyright=1&searchSwitch=%7B%22song%22%3A1%2C%22album%22%3A0%2C%22singer%22%3A0%2C%22tagSong%22%3A1%2C%22mvSong%22%3A0%2C%22bestShow%22%3A1%2C%22songlist%22%3A0%2C%22lyricSong%22%3A0%7D&sort=0&sid=USS";
const BOARD_LIMIT: u32 = 200;
const LIST_LIMIT: u32 = 30;
const SONG_LIMIT: u32 = 50;
const RECOMMEND_SORT: &str = "15127315";

// ---------- shared helpers ----------

fn code_ok(v: &Value) -> bool {
    let code = if v.get("code").is_some() { v.s("code") } else { v.s("returnCode") };
    code == OK
}

/// GET JSON and require `code == "000000"`, retrying like LX's `createHttpFetch`.
async fn get_ok(url: &str, hdrs: &[(&str, &str)]) -> Result<Value> {
    let mut last = anyhow!("no attempt");
    for _ in 0..3 {
        match get_json(url, hdrs).await {
            Ok(v) if code_ok(&v) => return Ok(v),
            Ok(v) => last = anyhow!("mg api code {} {}", v.s("code"), v.s("info")),
            Err(e) => last = e,
        }
    }
    Err(last.context(format!("mg GET {url}")))
}

/// Makes Migu image paths absolute https URLs.
fn abs_img(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else if let Some(rest) = s.strip_prefix("//") {
        Some(format!("https://{rest}"))
    } else if let Some(rest) = s.strip_prefix("http://") {
        Some(if rest.contains("migu.cn") { format!("https://{rest}") } else { s.to_string() })
    } else if s.starts_with("https://") {
        Some(s.to_string())
    } else if s.starts_with('/') {
        Some(format!("{IMG_HOST}{s}"))
    } else {
        None
    }
}

/// Largest cover of a song object: `img3` (800px) > `img2` (400) > `img1` (200), or the
/// biggest `albumImgs` entry (`imgSizeType` 03 = 800px; LX takes the 200px 01).
fn song_pic(v: &Value) -> Option<String> {
    for k in ["img3", "img2", "img1"] {
        if let Some(u) = abs_img(&v.s(k)) {
            return Some(u);
        }
    }
    let imgs = v.get("albumImgs")?.as_array()?;
    imgs.iter().max_by_key(|i| i.s("imgSizeType")).and_then(|i| abs_img(&i.s("img")))
}

/// Field kept as `Some` when present (even empty), as LX copies it verbatim.
fn opt_str(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str).map(str::to_string))
}

/// A JSON string or number as text.
fn vstr(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn non_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

fn singers(v: &Value) -> String {
    for k in ["singerList", "artists"] {
        if let Some(arr) = v.get(k).and_then(Value::as_array) {
            let s = join_singers(arr.iter().map(|a| a.s("name")));
            if !s.is_empty() {
                return s;
            }
        }
    }
    join_singers([v.s("singer")])
}

/// `duration` seconds, else `length` like "00:04:05".
fn interval(v: &Value) -> Option<String> {
    let d = v.u("duration");
    if d > 0 {
        return Some(format_play_time(d));
    }
    let len = v.s("length");
    let secs = len.split(':').try_fold(0u64, |acc, p| p.trim().parse::<u64>().ok().map(|n| acc * 60 + n))?;
    (secs > 0).then(|| format_play_time(secs))
}

/// One song from any Migu shape (search, resourceinfo/charts, playlist v2.0).
fn parse_song(v: &Value) -> Option<MusicInfo> {
    let song_id = non_empty(v.s("songId"))?;
    let name = non_empty(v.s("songName")).unwrap_or_else(|| v.s("name"));
    let mut m = MusicInfo::online(SOURCE, song_id, lx_core::util::decode_name(&name), singers(v));
    m.interval = interval(v);
    m.meta.album_name = lx_core::util::decode_name(&v.s("album"));
    m.meta.album_id = non_empty(v.s("albumId"));
    m.meta.pic_url = song_pic(v);
    m.meta.copyright_id = non_empty(v.s("copyrightId"));
    m.meta.lrc_url = opt_str(v, &["lrcUrl"]);
    m.meta.mrc_url = opt_str(v, &["mrcUrl", "mrcurl"]);
    m.meta.trc_url = opt_str(v, &["trcUrl"]);

    let formats = v.get("audioFormats").or_else(|| v.get("newRateFormats")).and_then(Value::as_array);
    for f in formats.into_iter().flatten() {
        let ty = match f.s("formatType").as_str() {
            "PQ" => "128k",
            "HQ" => "320k",
            "SQ" => "flac",
            "ZQ" | "ZQ24" => "flac24bit",
            _ => continue,
        };
        if m.meta._qualitys.contains_key(ty) {
            continue;
        }
        let size = ["size", "androidSize", "asize", "isize"].iter().map(|k| f.u(k)).find(|&n| n > 0);
        m.push_quality(ty, size.map(size_format), None);
    }
    Some(m)
}

/// Parses songs, dropping duplicates by `songId` (charts, playlists) or `copyrightId` (search).
fn parse_songs<'a>(items: impl IntoIterator<Item = &'a Value>, by_copyright: bool) -> Vec<MusicInfo> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter_map(parse_song)
        .filter(|m| {
            let key = if by_copyright { m.meta.copyright_id.clone() } else { Some(m.meta.song_id.clone()) };
            key.is_some_and(|k| seen.insert(k))
        })
        .collect()
}

/// LX `getMusicInfos`: song details by `songId` (resourceinfo.do takes songId, not copyrightId).
async fn music_infos(song_ids: &[&str]) -> Result<Vec<MusicInfo>> {
    let url = "https://c.musicapp.migu.cn/MIGUM2.0/v1.0/content/resourceinfo.do?resourceType=2";
    let mut out = Vec::new();
    for chunk in song_ids.chunks(100) {
        let ids = chunk.join("|");
        let mut last = anyhow!("no attempt");
        let mut body = None;
        for _ in 0..3 {
            match post_form(url, &[("resourceId", ids.as_str())], &[]).await {
                Ok(v) if code_ok(&v) => {
                    body = Some(v);
                    break;
                }
                Ok(v) => last = anyhow!("mg resourceinfo code {} {}", v.s("code"), v.s("info")),
                Err(e) => last = e,
            }
        }
        let body = body.ok_or(last)?;
        let data = body.get("data").unwrap_or(&body);
        let res = data.get("resource").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        out.extend(parse_songs(res, false));
    }
    Ok(out)
}

async fn music_info(song_id: &str) -> Result<Option<MusicInfo>> {
    Ok(music_infos(&[song_id]).await?.into_iter().next())
}

// ---------- search ----------

/// LX `createSignature` for jadeite search.
fn signature(time: &str, text: &str) -> (String, &'static str) {
    const DEVICE_ID: &str = "963B7AA0D21511ED807EE5846EC87D20";
    const SIGNATURE_MD5: &str = "6cdc72a439cef99a3418d2a78aa28c73";
    let sign = md5_hex(format!("{text}{SIGNATURE_MD5}yyapp2d16148780a1dcc7408e06336b98cfd50{DEVICE_ID}{time}"));
    (sign, DEVICE_ID)
}

/// Catalogue search has no Migu implementation: neither LX Music nor the
/// QueMusic / CyShineMusic reference projects ship artist / album / playlist
/// search for Migu, and no public endpoint could be verified. Returns an empty
/// page (instead of an error) so the merged `all` view keeps working.
pub async fn search_catalog(_keyword: &str, _kind: &str, _page: u32, _limit: u32) -> Result<CatalogResult> {
    Ok(CatalogResult::default())
}

/// Song search. `page` starts at 1.
pub async fn search(keyword: &str, page: u32, limit: u32) -> Result<SearchResult> {
    let page = page.max(1);
    let limit = if limit == 0 { 20 } else { limit };
    let url = format!("{SEARCH_URL}&pageSize={limit}&text={}&pageNo={page}", urlencoding::encode(keyword));
    let time = now_ms().to_string();
    let (sign, device_id) = signature(&time, keyword);
    let hdrs = [
        ("uiVersion", "A_music_3.6.1"),
        ("deviceId", device_id),
        ("timestamp", time.as_str()),
        ("sign", sign.as_str()),
        ("channel", "0146921"),
        ("User-Agent", UA_ANDROID),
    ];
    let body = get_ok(&url, &hdrs).await.context("mg search")?;
    let data = body.get("songResultData");
    let groups = data.and_then(|d| d.get("resultList")).and_then(Value::as_array);
    let items = groups.into_iter().flatten().filter_map(Value::as_array).flatten();
    let list = parse_songs(items, true);
    let total = data.map(|d| d.u("totalCount")).unwrap_or(0);
    Ok(SearchResult {
        list,
        all_page: total.div_ceil(limit as u64) as u32,
        total,
        limit,
        source: SOURCE.into(),
    })
}

/// Search box suggestions (LX disabled its dead v3 endpoint; this is the music.migu.cn v5 one).
pub async fn tip_search(keyword: &str) -> Result<Vec<String>> {
    if keyword.trim().is_empty() {
        return Ok(vec![]);
    }
    let url = format!(
        "https://app.u.nf.migu.cn/pc/resource/content/tone_search_suggest/v1.0?text={}",
        urlencoding::encode(keyword)
    );
    let body = get_ok(&url, &[("Referer", "https://music.migu.cn/v5/")]).await.context("mg tip search")?;
    let data = body.get("data").cloned().unwrap_or_default();
    let mut seen = HashSet::new();
    let pick = |key: &str, name: &str| -> Vec<String> {
        data.get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|i| i.s(name)).collect())
            .unwrap_or_default()
    };
    let mut out = pick("singerList", "singerName");
    out.extend(pick("songList", "songName"));
    out.retain(|s| !s.is_empty() && seen.insert(s.clone()));
    Ok(out)
}

/// Hot search keywords.
pub async fn hot_search() -> Result<Vec<String>> {
    let body = match get_ok("https://jadeite.migu.cn/music_search/v3/search/hotword", &[]).await {
        Ok(b) => b,
        Err(_) => get_ok("http://jadeite.migu.cn:7090/music_search/v3/search/hotword", &[]).await.context("mg hot search")?,
    };
    let list = body
        .pointer("/data/hotwords/0/hotwordList")
        .and_then(Value::as_array)
        .context("mg hot search: no hotwordList")?;
    Ok(list
        .iter()
        // `url` entries are promos ("听书赢好礼") that LX shows too; skip them.
        .filter(|i| i.s("resourceType") == "song" && i.s("url").is_empty())
        .map(|i| i.s("word"))
        .filter(|w| !w.is_empty())
        .collect())
}

// ---------- lyrics / pic ----------

async fn fetch_text(url: &str) -> Result<String> {
    let mut last = anyhow!("no attempt");
    for _ in 0..3 {
        let mut req = client().get(url);
        for (k, v) in APP_HEADERS {
            req = req.header(*k, *v);
        }
        match req.send().await {
            Ok(r) if r.status().is_success() => {
                let b = r.bytes().await.with_context(|| format!("read {url}"))?;
                return Ok(String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string());
            }
            Ok(r) if r.status().as_u16() == 404 => bail!("mg lyric 404: {url}"),
            Ok(r) => last = anyhow!("GET {url} -> {}", r.status()),
            Err(e) => last = e.into(),
        }
    }
    Err(last.context("mg lyric fetch failed"))
}

/// 咪咕搜索/详情接口只给歌名、歌手、专辑、封面、copyrightId 与歌词地址，
/// 没有曲目号、发行日期、流派、公司、BPM 这些字段，无可补的元数据。
pub async fn meta(_info: &MusicInfo) -> Result<Option<MusicMeta>> {
    Ok(None)
}

/// Lyrics for a song from this platform.
pub async fn lyric(info: &MusicInfo) -> Result<LyricInfo> {
    let own = || (info.meta.lrc_url.clone(), info.meta.mrc_url.clone(), info.meta.trc_url.clone());
    // LX refetches song info when `mrcUrl` is unknown (search results never carry it).
    let (lrc_url, mrc_url, trc_url) = if info.meta.mrc_url.is_none() {
        match music_info(&info.meta.song_id).await {
            Ok(Some(m)) => (m.meta.lrc_url.or(info.meta.lrc_url.clone()), m.meta.mrc_url, m.meta.trc_url),
            _ => own(),
        }
    } else {
        own()
    };
    let lrc_url = lrc_url.filter(|s| !s.is_empty());
    let mrc_url = mrc_url.filter(|s| !s.is_empty());

    let trc = async {
        match trc_url.filter(|s| !s.is_empty()) {
            Some(u) => fetch_text(&u).await.ok().filter(|t| !t.trim().is_empty()),
            None => None,
        }
    };
    let (main, tlyric) = tokio::join!(main_lyric(&info.name, lrc_url, mrc_url), trc);
    let (lyric, lxlyric) = main?;
    Ok(LyricInfo { lyric, tlyric, rlyric: None, lxlyric })
}

/// MRC first (plain + per-word), LRC as fallback.
async fn main_lyric(name: &str, lrc_url: Option<String>, mrc_url: Option<String>) -> Result<(String, Option<String>)> {
    if let Some(u) = &mrc_url {
        let parsed = fetch_text(u).await.and_then(|t| mrc::decrypt(&t)).map(|t| mrc::parse(&t));
        match parsed {
            Ok((lrc, lx)) if !lrc.is_empty() => return Ok((lrc, non_empty(lx))),
            _ if lrc_url.is_some() => {}
            Ok(_) => bail!("mg lyric: empty mrc for {name}"),
            Err(e) => return Err(e),
        }
    }
    match &lrc_url {
        Some(u) => Ok((fetch_text(u).await?, None)),
        None => bail!("mg lyric: no lyric url for {name}"),
    }
}

/// Cover URL when `info.meta.pic_url` is empty.
pub async fn pic(info: &MusicInfo) -> Result<Option<String>> {
    if let Some(p) = info.meta.pic_url.as_deref().and_then(abs_img) {
        return Ok(Some(p));
    }
    Ok(music_info(&info.meta.song_id).await.context("mg pic")?.and_then(|m| m.meta.pic_url))
}

// ---------- charts ----------

/// LX's fixed chart list (`mg/leaderboard.js`) minus 欧美榜 19190036, which now answers
/// `302001 columnInfo 为空`.
const BOARDS: &[(&str, &str)] = &[
    ("27553319", "新歌榜"),
    ("27186466", "热歌榜"),
    ("27553408", "原创榜"),
    ("75959118", "音乐风向榜"),
    ("76557036", "彩铃分贝榜"),
    ("76557745", "会员臻爱榜"),
    ("23189800", "港台榜"),
    ("23189399", "内地榜"),
    ("83176390", "国风金曲榜"),
];

/// All charts of this platform. Covers and extra charts come from one rank-index call;
/// when that fails the fixed list is returned without covers.
pub async fn leaderboards() -> Result<Vec<BoardItem>> {
    let mut live: Vec<(String, String, Option<String>)> = Vec::new();
    if let Ok(body) = get_ok("https://app.c.nf.migu.cn/pc/bmw/rank/rank-index/v1.0", APP_HEADERS).await {
        fn walk(items: &[Value], out: &mut Vec<(String, String, Option<String>)>) {
            for it in items {
                let id = it.s("rankId");
                if !id.is_empty() {
                    if !out.iter().any(|(i, ..)| *i == id) {
                        out.push((id, it.s("rankName"), abs_img(&it.s("imageUrl"))));
                    }
                } else if let Some(c) = it.get("contents").and_then(Value::as_array) {
                    walk(c, out);
                }
            }
        }
        if let Some(c) = body.pointer("/data/contents").and_then(Value::as_array) {
            walk(c, &mut live);
        }
    }
    let board = |id: &str, name: String, pic| BoardItem { id: format!("{SOURCE}__{id}"), name, bangid: id.into(), pic };
    let mut list: Vec<BoardItem> = BOARDS
        .iter()
        .map(|(id, name)| match live.iter().find(|(i, ..)| i == id) {
            Some((_, n, pic)) => board(id, non_empty(n.clone()).unwrap_or_else(|| name.to_string()), pic.clone()),
            None => board(id, name.to_string(), None),
        })
        .collect();
    for (id, name, pic) in live {
        if !list.iter().any(|b| b.bangid == id) && !name.is_empty() {
            list.push(board(&id, name, pic));
        }
    }
    Ok(list)
}

/// Songs of one chart. `page` starts at 1. Migu returns the whole chart (50–100 songs) at
/// once, so pages after the first are empty.
pub async fn leaderboard_list(bangid: &str, page: u32) -> Result<BoardListResult> {
    let bangid = bangid.trim_start_matches("mg__");
    let url = format!("https://app.c.nf.migu.cn/MIGUM2.0/v1.0/content/querycontentbyId.do?columnId={bangid}&needAll=0");
    let body = get_ok(&url, &[]).await.with_context(|| format!("mg board {bangid}"))?;
    let contents = body.pointer("/columnInfo/contents").and_then(Value::as_array).context("mg board: no contents")?;
    let list = parse_songs(contents.iter().filter_map(|c| c.get("objectInfo")), false);
    let total = list.len() as u64;
    Ok(BoardListResult {
        list: if page <= 1 { list } else { vec![] },
        total,
        limit: BOARD_LIMIT,
        page: page.max(1),
        source: SOURCE.into(),
    })
}

// ---------- playlists ----------

/// Sort options of the playlist square. Migu only has 推荐.
pub fn songlist_sorts() -> Vec<SongListSort> {
    vec![SongListSort { id: RECOMMEND_SORT.into(), name: "推荐".into() }]
}

/// Tag groups of the playlist square.
pub async fn songlist_tags() -> Result<TagsResult> {
    let body = get_ok("https://app.c.nf.migu.cn/pc/v1.0/template/musiclistplaza-taglist/release", H5_HEADERS)
        .await
        .context("mg songlist tags")?;
    let groups = body.get("data").and_then(Value::as_array).context("mg tags: no data")?;
    let tags_of = |g: &Value| -> Vec<Tag> {
        g.get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let t = c.get("texts")?.as_array()?;
                let name = t.first()?.as_str()?.to_string();
                let id = t.get(1)?.as_str()?.to_string();
                Some(Tag { id, name })
            })
            .collect()
    };
    Ok(TagsResult {
        hot_tag: groups.first().map(tags_of).unwrap_or_default(),
        tags: groups
            .iter()
            .skip(1)
            .map(|g| TagGroup { name: g.pointer("/header/title").map(vstr).unwrap_or_default(), list: tags_of(g) })
            .collect(),
        source: SOURCE.into(),
    })
}


/// LX `filterList2`: recommend page, nested `contents` with `resType == 2021` playlists.
fn collect_recommend(items: &[Value], out: &mut Vec<SongListItem>, ids: &mut HashSet<String>) {
    for it in items {
        if let Some(c) = it.get("contents").and_then(Value::as_array) {
            collect_recommend(c, out, ids);
        } else if it.s("resType") == "2021" && ids.insert(it.s("resId")) {
            out.push(SongListItem {
                id: it.s("resId"),
                name: it.s("txt"),
                img: abs_img(&it.s("img")).unwrap_or_default(),
                desc: non_empty(it.s("txt2")),
                source: SOURCE.into(),
                ..Default::default()
            });
        }
    }
}

/// Playlist cards. Empty `tag_id` means all. `page` starts at 1.
pub async fn songlist_list(sort_id: &str, tag_id: &str, page: u32) -> Result<SongListPage> {
    let _ = sort_id; // only 推荐 exists
    let page = page.max(1);
    let url = if tag_id.is_empty() {
        format!("https://app.c.nf.migu.cn/pc/bmw/page-data/playlist-square-recommend/v1.0?templateVersion=2&pageNo={page}")
    } else {
        format!(
            "https://app.c.nf.migu.cn/pc/v1.0/template/musiclistplaza-listbytag/release?pageNumber={page}&templateVersion=2&tagId={}",
            urlencoding::encode(tag_id)
        )
    };
    let body = get_ok(&url, H5_HEADERS).await.context("mg songlist list")?;
    let data = body.get("data").context("mg songlist: no data")?;
    let mut total = 99_999; // LX: the API gives no count
    let list = if let Some(c) = data.get("contents").and_then(Value::as_array) {
        let mut out = Vec::new();
        collect_recommend(c, &mut out, &mut HashSet::new());
        out
    } else {
        // Past the last page the API answers 000000 with no items and no nextPageUrl.
        let groups = data.get("contentItemList").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let items = groups.iter().find_map(|g| g.get("itemList").and_then(Value::as_array)).cloned().unwrap_or_default();
        let list: Vec<SongListItem> = items
            .iter()
            .map(|it| SongListItem {
                id: it.pointer("/logEvent/contentId").map(vstr).unwrap_or_default(),
                name: it.s("title"),
                img: abs_img(&it.s("imageUrl")).unwrap_or_default(),
                author: String::new(),
                play_count: it.pointer("/barList/0/title").map(vstr).unwrap_or_default(),
                source: SOURCE.into(),
                ..Default::default()
            })
            .filter(|i| !i.id.is_empty())
            .collect();
        if data.s("nextPageUrl").is_empty() {
            total = (page as u64 - 1) * LIST_LIMIT as u64 + list.len() as u64;
        }
        list
    };
    Ok(SongListPage { list, total, page, limit: LIST_LIMIT, source: SOURCE.into() })
}

static ID_PARAM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:playlistId|[?&]id)=(\d+)").expect("regex"));
static ID_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/playlist/(\d+)").expect("regex"));

fn playlist_id(s: &str) -> Option<String> {
    let s = s.trim();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return Some(s.to_string());
    }
    ID_PARAM.captures(s).or_else(|| ID_PATH.captures(s)).map(|c| c[1].to_string())
}

/// Accepts a numeric id, a share URL with `id=`/`playlistId=`, a `/playlist/<id>` URL, or a
/// short link (followed once, like LX `getDetailUrl`).
async fn resolve_playlist_id(id: &str) -> Result<String> {
    if let Some(i) = playlist_id(id) {
        return Ok(i);
    }
    if !id.contains(['?', '&', ':', '/']) {
        bail!("mg playlist: bad id {id}");
    }
    let resp = client()
        .get(id)
        .header("User-Agent", UA_IPHONE)
        .send()
        .await
        .with_context(|| format!("mg playlist link {id}"))?;
    playlist_id(resp.url().as_str()).with_context(|| format!("mg playlist: no id in {}", resp.url()))
}

/// Playlist detail with its songs. `id` is the playlist id as returned in `SongListItem.id`.
pub async fn songlist_detail(id: &str, page: u32) -> Result<SongListDetail> {
    let id = resolve_playlist_id(id).await?;
    let page = page.max(1);
    let songs_url = format!(
        "https://app.c.nf.migu.cn/MIGUM3.0/resource/playlist/song/v2.0?pageNo={page}&pageSize={SONG_LIMIT}&playlistId={id}"
    );
    let info_url = format!("https://c.musicapp.migu.cn/MIGUM3.0/resource/playlist/v2.0?playlistId={id}");
    let (songs, info) = tokio::join!(get_ok(&songs_url, H5_HEADERS), get_ok(&info_url, H5_HEADERS));
    let songs = songs.with_context(|| format!("mg playlist songs {id}"))?;
    let d = songs.get("data").context("mg playlist: no data")?;
    let list = parse_songs(d.get("songList").and_then(Value::as_array).into_iter().flatten(), false);
    let info = match info {
        Ok(b) => {
            let i = b.get("data").cloned().unwrap_or_default();
            SongListInfo {
                name: i.s("title"),
                img: i.pointer("/imgItem/img").and_then(|v| abs_img(&vstr(v))).unwrap_or_default(),
                desc: non_empty(i.s("summary")),
                author: i.s("ownerName"),
                play_count: format_play_count(i.pointer("/opNumItem/playNum").and_then(Value::as_u64).unwrap_or(0)),
            }
        }
        Err(_) => SongListInfo::default(),
    };
    Ok(SongListDetail { list, page, limit: SONG_LIMIT, total: d.u("totalCount"), source: SOURCE.into(), info })
}

/// Migu's CDN (d.musicapp.migu.cn) ignores resize parameters and serves fixed sizes, so the
/// URL is kept; songs already carry the 800px variant. Plain-http Migu links become https.
pub fn resize_pic(url: &str, px: u32) -> String {
    let _ = px;
    match url.strip_prefix("http://") {
        Some(rest) if rest.contains("migu.cn") => format!("https://{rest}"),
        _ => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_pics() {
        assert_eq!(playlist_id("232896188").as_deref(), Some("232896188"));
        assert_eq!(
            playlist_id("https://h5.nf.migu.cn/app/v4/p/share/playlist/index.html?id=184187437&channel=0146921").as_deref(),
            Some("184187437")
        );
        assert_eq!(playlist_id("https://music.migu.cn/v5/#/playlist?playlistId=221573417").as_deref(), Some("221573417"));
        assert_eq!(playlist_id("https://music.migu.cn/v3/music/playlist/161044573?page=1").as_deref(), Some("161044573"));
        assert_eq!(abs_img("/data/a.webp").as_deref(), Some("https://d.musicapp.migu.cn/data/a.webp"));
        assert_eq!(resize_pic("http://d.musicapp.migu.cn/x.webp", 600), "https://d.musicapp.migu.cn/x.webp");
    }

    #[test]
    fn song_shapes() {
        let v = json!({"songId":"6868","copyrightId":"60054701941","songName":"我的地盘","singer":"周杰伦",
            "length":"00:04:05","album":"七里香","albumId":"7949","mrcUrl":"",
            "albumImgs":[{"imgSizeType":"01","img":"https://x/1.webp"},{"imgSizeType":"03","img":"https://x/3.webp"}],
            "newRateFormats":[{"formatType":"PQ","size":"3916071"},{"formatType":"ZQ","androidSize":"53929288"}]});
        let m = parse_song(&v).unwrap();
        assert_eq!(m.id, "mg_6868");
        assert_eq!(m.interval.as_deref(), Some("04:05"));
        assert_eq!(m.meta.pic_url.as_deref(), Some("https://x/3.webp"));
        assert_eq!(m.meta.mrc_url.as_deref(), Some(""));
        assert_eq!(m.meta.qualitys.len(), 2);
        assert_eq!(m.meta.qualitys[1].ty, "flac24bit");
    }
}

// ---------------------------------------------------------------- album / artist detail

/// 咪咕 catalogue detail is not wired up yet; `catalogDetail` returns a clear error.
pub async fn album_detail(_id: &str, _page: u32) -> Result<lx_core::SongListDetail> {
    bail!("咪咕暂不支持专辑详情")
}

pub async fn artist_detail(_id: &str, _page: u32) -> Result<lx_core::SongListDetail> {
    bail!("咪咕暂不支持艺人详情")
}
