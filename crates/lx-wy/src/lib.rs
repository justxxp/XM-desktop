//! 网易云 NetEase (wy) adapter. Ported from LX Music `src/renderer/utils/musicSdk/wy` (Apache-2.0).
//!
//! Every platform crate exposes exactly these functions; `lx-service` dispatches to them.

mod crypto;
mod lyric;
mod quality;

use futures::future::try_join_all;
use lx_core::http::{client, get_json, post_form, ValueExt};
use lx_core::regex::Regex;
use lx_core::util::{format_play_count, format_play_time, join_singers, size_format};
use lx_core::*;
use std::future::Future;
use std::sync::LazyLock;

pub const SOURCE: &str = "wy";

const UA_LINUX: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/60.0.3112.90 Safari/537.36";
const EAPI_BATCH: &str = "https://interface.music.163.com/eapi/batch";
const EAPI_LYRIC: &str = "https://interface3.music.163.com/eapi/song/lyric/v1";
/// 网易云「音乐百科」——App 里那张「曲风 / 语种 / BPM / 乐谱」表就是这条接口。
/// 明文的 `/api/song/detail` 里没有这几个字段，只有这条有。eapi 加密，匿名可用。
const EAPI_WIKI: &str = "https://interface3.music.163.com/eapi/music/wiki/home/song/get";
const EAPI_WIKI_PATH: &str = "/api/song/play/about/block/page";
/// 百科接口要 App 版 cookie，否则回 404。
const EAPI_WIKI_COOKIE: &str = "appver=9.1.65";
/// The search API returns at most 20 songs per page whatever `limit` asks for.
const SEARCH_PAGE_MAX: u32 = 20;
const SONGLIST_LIMIT: u32 = 30;
const SONGLIST_DETAIL_LIMIT: u32 = 1000;
const LEADERBOARD_LIMIT: u32 = 100_000;
/// Ids per `/v3/song/detail` request.
const DETAIL_CHUNK: usize = 500;

// ---------------------------------------------------------------- requests

async fn weapi_post(path: &str, data: &Value) -> Result<Value> {
    let (params, enc) = crypto::weapi(&data.to_string());
    let url = format!("https://music.163.com/weapi{path}");
    post_form(
        &url,
        &[("params", &params), ("encSecKey", &enc)],
        &[("User-Agent", UA_LINUX), ("Origin", "https://music.163.com"), ("Referer", "https://music.163.com/")],
    )
    .await
}

async fn eapi_post(endpoint: &str, path: &str, data: &Value, cookie: Option<&str>) -> Result<Value> {
    let params = crypto::eapi(path, &data.to_string());
    let mut hdrs = vec![("User-Agent", UA_LINUX), ("Origin", "https://music.163.com")];
    if let Some(c) = cookie {
        hdrs.push(("Cookie", c));
    }
    post_form(endpoint, &[("params", &params)], &hdrs).await
}

/// Fails unless the body has `code: 200`.
fn ok_body(body: Value, what: &str) -> Result<Value> {
    match body.u("code") {
        200 => Ok(body),
        code => bail!("wy {what}: code {code}: {}", body.s("message")),
    }
}

/// LX retries most wy calls a few times; the API fails intermittently.
async fn retry<T, F, Fut>(tries: u32, mut f: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut last = anyhow!("no attempt");
    for _ in 0..tries.max(1) {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

// ---------------------------------------------------------------- songs

fn https(url: &str) -> String {
    match url.strip_prefix("http://") {
        Some(rest) if rest.contains(".music.126.net") => format!("https://{rest}"),
        _ => url.to_string(),
    }
}

/// One song object (`/v3/song/detail`, playlist `tracks`, search `simpleSongData`) -> MusicInfo.
/// Quality ladder follows LX: hires -> flac24bit, maxbr 999000 -> flac, 320000 -> 320k, 128000/192000 -> 128k.
fn to_music_info(item: &Value, privilege: Option<&Value>) -> Option<MusicInfo> {
    let song_id = item.s("id");
    if song_id.is_empty() {
        return None;
    }
    let al = &item["al"];
    let (name, singer, album) = match item.get("pc").filter(|p| p.is_object()) {
        // Cloud-disk uploads carry their own tags.
        Some(pc) => (pc.s("sn"), pc.s("ar"), pc.s("alb")),
        None => {
            let names = item["ar"].as_array().map(|a| a.iter().map(|x| x.s("name")).collect::<Vec<_>>()).unwrap_or_default();
            (item.s("name"), join_singers(names), al.s("name"))
        }
    };
    let mut m = MusicInfo::online(SOURCE, song_id, name, singer);
    let dt = item.u("dt") / 1000;
    m.interval = (dt > 0).then(|| format_play_time(dt));
    m.meta.album_name = album;
    m.meta.album_id = Some(al.s("id")).filter(|s| !s.is_empty() && s != "0");
    m.meta.pic_url = Some(https(&al.s("picUrl"))).filter(|s| !s.is_empty());

    // 详情接口（/v3/song/detail）额外带的元数据；搜索接口缺的就留空，下载前用 `meta()` 补。
    m.meta.track = Some(item.u("no")).filter(|v| *v > 0).map(|v| v as u32);
    m.meta.disc = item.s("disc").parse::<u32>().ok().filter(|v| *v > 0);
    m.meta.track_total = Some(al.u("size")).filter(|v| *v > 0).map(|v| v as u32);
    m.meta.date = Some(al.u("publishTime")).filter(|v| *v > 0).and_then(date_ymd_ms);
    m.meta.label = Some(al.s("company")).filter(|s| !s.is_empty());
    m.meta.album_artist = al["artists"]
        .get(0)
        .map(|a| a.s("name"))
        .filter(|s| !s.is_empty())
        .or_else(|| Some(al["artist"].s("name")).filter(|s| !s.is_empty()));
    m.meta.subtitle = ["tns", "alia", "alias"]
        .iter()
        .find_map(|k| item[*k].as_array().and_then(|a| a.first()).map(|v| v.as_str().unwrap_or_default().to_string()))
        .filter(|s| !s.is_empty());

    if let Some(p) = privilege {
        let size = |k: &str| item.get(k).filter(|v| v.is_object()).map(|v| size_format(v.u("size")));
        let maxbr = p.u("maxbr");
        if maxbr >= 128_000 {
            m.push_quality("128k", size("l"), None);
        }
        if maxbr >= 320_000 {
            m.push_quality("320k", size("h"), None);
        }
        if maxbr >= 999_000 {
            m.push_quality("flac", size("sq"), None);
        }
        if p.s("maxBrLevel") == "hires" {
            m.push_quality("flac24bit", size("hr"), None);
        }
    }
    Some(m)
}

/// Pairs `songs` with `privileges` by index, falling back to id lookup (LX `filterList`).
/// Songs without a privilege entry are dropped, as in LX.
/// `offset` is the index of `songs[0]` in the full list `privileges` belongs to.
fn songs_with_privileges(songs: &[Value], privileges: &[Value], equalizers: Option<&Value>, offset: usize) -> Vec<MusicInfo> {
    songs
        .iter()
        .enumerate()
        .filter_map(|(i, song)| {
            let id = song.s("id");
            let p = privileges.get(offset + i).filter(|p| p.s("id") == id).or_else(|| privileges.iter().find(|p| p.s("id") == id))?;
            let mut m = to_music_info(song, Some(p))?;
            // 流派来自响应顶层的 `equalizers: { "<songId>": "pop" }`（`/api/song/detail` 才有）
            if m.meta.genre.is_none() {
                m.meta.genre = equalizers.and_then(|e| e.get(&id)).map(|v| v.as_str().unwrap_or_default().to_string()).filter(|s| !s.is_empty());
            }
            Some(m)
        })
        .collect()
}

/// `/weapi/v3/song/detail` for any number of ids (batched).
async fn song_details(ids: &[String]) -> Result<Vec<MusicInfo>> {
    let chunks = ids.chunks(DETAIL_CHUNK).map(|chunk| async move {
        let nums: Vec<u64> = chunk.iter().filter_map(|id| id.parse().ok()).collect();
        let c = serde_json::to_string(&nums.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>())?;
        let ids = serde_json::to_string(&nums)?;
        let data = json!({ "c": c, "ids": ids });
        let body = retry(3, || weapi_post("/v3/song/detail", &data)).await?;
        let body = ok_body(body, "song detail")?;
        let empty = vec![];
        let songs = body["songs"].as_array().unwrap_or(&empty);
        let privileges = body["privileges"].as_array().unwrap_or(&empty);
        Ok::<_, Error>(songs_with_privileges(songs, privileges, body.get("equalizers"), 0))
    });
    Ok(try_join_all(chunks).await?.into_iter().flatten().collect())
}

// ---------------------------------------------------------------- search

/// Song search. `page` starts at 1.
///
/// 走明文 `cloudsearch/pc`（和下面的 catalogue 搜索同一个接口，type=1 是歌曲）。
/// 之前那条 `eapi` 的 `/api/search/song/list/page` 在真机上直接报错（加密参数
/// 随客户端版本变），而这个明文接口实测可用、字段也没差。
pub async fn search(keyword: &str, page: u32, limit: u32) -> Result<SearchResult> {
    let page = page.max(1);
    let limit = if limit == 0 { SEARCH_PAGE_MAX } else { limit.min(SEARCH_PAGE_MAX) };
    let url = format!(
        "https://music.163.com/api/cloudsearch/pc?s={}&type=1&limit={limit}&offset={}",
        lx_core::urlencoding::encode(keyword),
        (page - 1) * limit,
    );
    let body = retry(3, || async {
        let b = get_json(&url, &[("Referer", "https://music.163.com/"), ("Cookie", "appver=2.0.2")]).await?;
        let code = b.get("code").and_then(Value::as_i64).unwrap_or(0);
        if code != 200 {
            let msg = b.s("message");
            if code == -462 || code == -460 {
                bail!("网易云风控（{code}），等一会儿再试");
            }
            bail!("wy search: code {code}{}", if msg.is_empty() { String::new() } else { format!(": {msg}") });
        }
        Ok(b)
    })
    .await?;
    let result = &body["result"];
    let list: Vec<MusicInfo> = result["songs"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| to_music_info(s, s.get("privilege").filter(|p| p.is_object())))
                .collect()
        })
        .unwrap_or_default();
    let mut list = list;
    // 搜索只带 l/h/sq/hr，母带与全景声（jm/je/sk）要问一次歌曲详情
    quality::enrich(&mut list).await;
    let total = result.u("songCount");
    Ok(SearchResult { list, all_page: total.div_ceil(limit as u64) as u32, total, limit, source: SOURCE.into() })
}

/// Catalogue search — artists / albums / playlists (`/api/cloudsearch/pc`).
///
/// This is the plain (unencrypted) web endpoint: only a `Referer` and the
/// `appver` cookie are needed. NetEase rate-limits the `playlist` branch with
/// `code -462` when it wants a captcha, so that branch can legitimately fail
/// while artists/albums keep working.
pub async fn search_catalog(keyword: &str, kind: &str, page: u32, limit: u32) -> Result<CatalogResult> {
    let (ty, field, count_key) = match kind {
        "artist" => (100u32, "artists", "artistCount"),
        "album" => (10, "albums", "albumCount"),
        "playlist" => (1000, "playlists", "playlistCount"),
        other => bail!("wy catalogue: unknown kind `{other}`"),
    };
    let page = page.max(1);
    let limit = limit.clamp(1, 100);
    let url = format!(
        "https://music.163.com/api/cloudsearch/pc?s={}&type={ty}&limit={limit}&offset={}",
        lx_core::urlencoding::encode(keyword),
        (page - 1) * limit,
    );
    let body = get_json(&url, &[("Referer", "https://music.163.com/"), ("Cookie", "appver=2.0.2")]).await?;
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code != 200 {
        let msg = body.s("message");
        if code == -462 || code == -460 {
            bail!("网易云风控（{code}），等一会儿再试");
        }
        bail!("wy catalogue: code {code}{}", if msg.is_empty() { String::new() } else { format!(": {msg}") });
    }
    let result = &body["result"];
    let mut list = Vec::new();
    for row in result[field].as_array().into_iter().flatten() {
        let id = row.s("id");
        let name = row.s("name");
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let cover = match field {
            "artists" => row.s("picUrl"),
            "albums" => {
                let p = row.s("picUrl");
                if p.is_empty() { row.s("blurPicUrl") } else { p }
            }
            _ => row.s("coverImgUrl"),
        };
        let creator = match field {
            "artists" => String::new(),
            "albums" => row["artist"].s("name"),
            _ => row["creator"].s("nickname"),
        };
        let count = match field {
            "artists" => Some(row.u("musicSize")).filter(|n| *n > 0),
            "albums" => Some(row.u("size")).filter(|n| *n > 0),
            _ => Some(row.u("trackCount")).filter(|n| *n > 0),
        };
        let mut parts: Vec<String> = Vec::new();
        if !creator.is_empty() {
            parts.push(creator.clone());
        }
        if let Some(n) = count {
            parts.push(format!("{n} 首"));
        }
        if field == "artists" {
            let albums = row.u("albumSize");
            if albums > 0 {
                parts.push(format!("{albums} 张专辑"));
            }
        }
        list.push(CatalogItem {
            id,
            name,
            kind: kind.into(),
            source: SOURCE.into(),
            cover: (!cover.is_empty()).then(|| cover.clone()),
            creator: (!creator.is_empty()).then_some(creator),
            count,
            subtitle: parts.join(" · "),
        });
    }
    let total = result.u(count_key);
    Ok(CatalogResult { all_page: (total as f64 / limit as f64).ceil() as u32, list, total })
}

/// Search box suggestions (`name - singer`).
pub async fn tip_search(keyword: &str) -> Result<Vec<String>> {
    let body = ok_body(weapi_post("/search/suggest/web", &json!({ "s": keyword })).await?, "tip search")?;
    Ok(body["result"]["songs"]
        .as_array()
        .map(|songs| {
            songs
                .iter()
                .map(|s| {
                    let artists = s["artists"].as_array().map(|a| a.iter().map(|x| x.s("name")).collect::<Vec<_>>()).unwrap_or_default();
                    format!("{} - {}", s.s("name"), join_singers(artists))
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Hot search keywords.
///
/// 同上是明文接口：`/api/search/chart/detail?id=HOT_SEARCH_SONG#@#`（实测 200，
/// 返回 data.itemList[].searchWord）。eapi 那条在真机上拿不到数据，热门区就一片空。
pub async fn hot_search() -> Result<Vec<String>> {
    let url = "https://music.163.com/api/search/chart/detail?id=HOT_SEARCH_SONG%23%40%23";
    let body = retry(3, || async {
        let b = get_json(url, &[("Referer", "https://music.163.com/"), ("Cookie", "appver=2.0.2")]).await?;
        let code = b.get("code").and_then(Value::as_i64).unwrap_or(0);
        if code != 200 {
            bail!("wy hot search: code {code}");
        }
        Ok(b)
    })
    .await?;
    Ok(body["data"]["itemList"]
        .as_array()
        .map(|a| a.iter().map(|i| i.s("searchWord")).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default())
}

// ---------------------------------------------------------------- lyric / pic

/// Lyrics for a song from this platform.
///
/// `lv`/`yv` must be `-1`, not `0`: with `0` the API answers the newer JSON
/// rich-text body and leaves `yrc` empty, so the per-word lyric (YRC) never
/// arrives. `-1` returns plain LRC plus the timed YRC lines — the same source
/// QueMusic reads, with no user api script in the path.
pub async fn lyric(info: &MusicInfo) -> Result<LyricInfo> {
    let id = &info.meta.song_id;
    const FIELDS: &str = "cp=false&lv=-1&tv=-1&rv=-1&kv=-1&yv=-1&ytv=-1&yrv=-1";
    // Plain endpoint first (verified 200 with yrc); the encrypted eapi path is
    // kept as a fallback because its key chain has gone stale before.
    let plain = format!("https://music.163.com/api/song/lyric/v1?id={id}&{FIELDS}");
    let hdrs = [
        ("User-Agent", UA_LINUX),
        ("Referer", "https://music.163.com/"),
        ("Cookie", "appver=2.0.2"),
    ];
    let body = match get_json(&plain, &hdrs).await {
        Ok(b) if b.u("code") == 200 => b,
        _ => {
            let data = json!({
                "id": id, "cp": false, "lv": -1, "tv": -1, "rv": -1, "kv": -1, "yv": -1, "ytv": -1, "yrv": -1,
            });
            ok_body(eapi_post(EAPI_LYRIC, "/api/song/lyric/v1", &data, Some("appver=2.0.2")).await?, "lyric")?
        }
    };
    let p = lyric::from_body(&body);
    // A few songs carry only a per-word lyric and no plain `lrc` body at all.
    if p.lyric.trim().is_empty() && p.lxlyric.trim().is_empty() {
        bail!("wy lyric: no lyric for {id}");
    }
    let keep = |s: String| Some(s).filter(|s| lyric::has_text(s));
    Ok(LyricInfo {
        lyric: p.lyric,
        tlyric: keep(p.tlyric),
        rlyric: keep(p.rlyric),
        lxlyric: Some(p.lxlyric).filter(|s| !s.is_empty()),
    })
}

/// Cover URL when `info.meta.pic_url` is empty (album art from song detail, original size).
pub async fn pic(info: &MusicInfo) -> Result<Option<String>> {
    if let Some(url) = info.meta.pic_url.as_deref().filter(|u| !u.is_empty()) {
        return Ok(Some(url.to_string()));
    }
    let id: u64 = info.meta.song_id.parse().with_context(|| format!("wy pic: bad song id {:?}", info.meta.song_id))?;
    let body = weapi_post("/v3/song/detail", &json!({ "c": format!("[{{\"id\":{id}}}]"), "ids": format!("[{id}]") })).await?;
    let body = ok_body(body, "song detail")?;
    Ok(Some(https(&body["songs"][0]["al"].s("picUrl"))).filter(|s| !s.is_empty()))
}

/// Rewrites a cover URL from this platform's CDN to about `px`×`px` when the CDN
/// supports sizing (the UI asks for ~600 px artwork); otherwise returns it unchanged.
pub fn resize_pic(url: &str, px: u32) -> String {
    let base = url.split(['?', '#']).next().unwrap_or(url);
    let host = base.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
    if !host.ends_with(".music.126.net") {
        return url.to_string();
    }
    format!("{}?param={px}y{px}", https(base))
}

// ---------------------------------------------------------------- leaderboards

/// LX's static chart list, used when `/weapi/toplist` fails.
const TOP_LIST: &[(&str, &str)] = &[
    ("19723756", "飙升榜"), ("3779629", "新歌榜"), ("2884035", "原创榜"), ("3778678", "热歌榜"),
    ("991319590", "说唱榜"), ("71384707", "古典榜"), ("1978921795", "电音榜"), ("5453912201", "黑胶VIP爱听榜"),
    ("71385702", "ACG榜"), ("745956260", "韩语榜"), ("10520166", "国电榜"), ("180106", "UK排行榜周榜"),
    ("60198", "美国Billboard榜"), ("3812895", "Beatport全球电子舞曲榜"), ("21845217", "KTV唛榜"), ("60131", "日本Oricon榜"),
    ("2809513713", "欧美热歌榜"), ("2809577409", "欧美新歌榜"), ("27135204", "法国 NRJ Vos Hits 周榜"), ("3001835560", "ACG动画榜"),
    ("3001795926", "ACG游戏榜"), ("3001890046", "ACG VOCALOID榜"), ("3112516681", "中国新乡村音乐排行榜"), ("5059644681", "日语榜"),
    ("5059633707", "摇滚榜"), ("5059642708", "国风榜"), ("5338990334", "潜力爆款榜"), ("5059661515", "民谣榜"),
    ("6688069460", "听歌识曲榜"), ("6723173524", "网络热歌榜"), ("6732051320", "俄语榜"), ("6732014811", "越南语榜"),
    ("6886768100", "中文DJ榜"), ("6939992364", "俄罗斯top hit流行音乐榜"), ("7095271308", "泰语榜"), ("7356827205", "BEAT排行榜"),
    ("7603212484", "LOOK直播歌曲榜"), ("7775163417", "赏音榜"), ("7785123708", "黑胶VIP新歌榜"), ("7785066739", "黑胶VIP热歌榜"),
    ("7785091694", "黑胶VIP爱搜榜"),
];

fn board(bangid: String, name: String, pic: Option<String>) -> BoardItem {
    BoardItem { id: format!("wy__{bangid}"), name, bangid, pic }
}

/// All charts of this platform, live from `/weapi/toplist` (with covers); LX's static list on failure.
pub async fn leaderboards() -> Result<Vec<BoardItem>> {
    let live = async {
        let body = ok_body(weapi_post("/toplist", &json!({})).await?, "toplist")?;
        let list: Vec<BoardItem> = body["list"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|b| !b.s("id").is_empty())
                    .map(|b| board(b.s("id"), b.s("name"), Some(https(&b.s("coverImgUrl"))).filter(|s| !s.is_empty())))
                    .collect()
            })
            .unwrap_or_default();
        if list.is_empty() {
            bail!("wy toplist: empty");
        }
        Ok::<_, Error>(list)
    };
    Ok(live.await.unwrap_or_else(|_| TOP_LIST.iter().map(|(id, name)| board(id.to_string(), name.to_string(), None)).collect()))
}

/// Raw playlist body: `playlist.{trackIds,tracks,…}` + `privileges`.
async fn playlist_raw(id: &str, eapi: bool, cookie: Option<&str>) -> Result<Value> {
    retry(3, || async {
        let body = if eapi {
            let data = json!({ "id": id, "n": 100_000, "s": 8 });
            eapi_post(EAPI_BATCH, "/api/v3/playlist/detail", &data, Some(cookie.unwrap_or("MUSIC_U="))).await?
        } else {
            weapi_post("/v3/playlist/detail", &json!({ "id": id, "n": 100_000, "p": 1 })).await?
        };
        let body = ok_body(body, "playlist detail")?;
        if !body["playlist"]["trackIds"].is_array() {
            bail!("wy playlist detail: no trackIds for {id}");
        }
        Ok(body)
    })
    .await
}

/// Songs `[start, end)` of a playlist body: from its own tracks when complete, else via song detail.
async fn playlist_songs(body: &Value, start: usize, end: usize) -> Result<Vec<MusicInfo>> {
    let empty = vec![];
    let pl = &body["playlist"];
    let track_ids = pl["trackIds"].as_array().unwrap_or(&empty);
    let tracks = pl["tracks"].as_array().unwrap_or(&empty);
    let privileges = body["privileges"].as_array().unwrap_or(&empty);
    let (start, end) = (start.min(track_ids.len()), end.min(track_ids.len()));
    if tracks.len() == track_ids.len() && privileges.len() == track_ids.len() {
        return Ok(songs_with_privileges(&tracks[start..end], privileges, body.get("equalizers"), start));
    }
    let ids: Vec<String> = track_ids[start..end].iter().map(|t| t.s("id")).collect();
    song_details(&ids).await
}

/// Songs of one chart (all of them on page 1; charts are not paged).
pub async fn leaderboard_list(bangid: &str, page: u32) -> Result<BoardListResult> {
    let page = page.max(1);
    let body = playlist_raw(bangid, false, None).await?;
    let list = if page == 1 { playlist_songs(&body, 0, usize::MAX).await? } else { vec![] };
    let total = body["playlist"]["trackIds"].as_array().map_or(0, |a| a.len()) as u64;
    Ok(BoardListResult { list, total, limit: LEADERBOARD_LIMIT, page, source: SOURCE.into() })
}

// ---------------------------------------------------------------- song lists

/// Sort options of the playlist square. LX only offers 最热 (its 最新 is commented out upstream).
pub fn songlist_sorts() -> Vec<SongListSort> {
    vec![SongListSort { id: "hot".into(), name: "最热".into() }]
}

/// Tag groups of the playlist square.
pub async fn songlist_tags() -> Result<TagsResult> {
    let (cat, hot) = tokio::join!(
        retry(3, || async { ok_body(weapi_post("/playlist/catalogue", &json!({})).await?, "playlist catalogue") }),
        retry(3, || async { ok_body(weapi_post("/playlist/hottags", &json!({})).await?, "playlist hottags") }),
    );
    let cat = cat?;
    let tag = |name: String| Tag { id: name.clone(), name };
    let empty = vec![];
    let sub = cat["sub"].as_array().unwrap_or(&empty);
    let mut keys: Vec<(&String, &Value)> = cat["categories"].as_object().map(|o| o.iter().collect()).unwrap_or_default();
    keys.sort_by_key(|(k, _)| k.parse::<u32>().unwrap_or(u32::MAX));
    let tags = keys
        .into_iter()
        .map(|(key, name)| TagGroup {
            name: name.as_str().unwrap_or_default().to_string(),
            list: sub.iter().filter(|s| s.s("category") == *key).map(|s| tag(s.s("name"))).collect(),
        })
        .collect();
    let hot_tag = hot
        .ok()
        .and_then(|h| h["tags"].as_array().map(|a| a.iter().map(|t| tag(t["playlistTag"].s("name"))).filter(|t| !t.id.is_empty()).collect()))
        .unwrap_or_default();
    Ok(TagsResult { hot_tag, tags, source: SOURCE.into() })
}

fn date_ymd(ms: u64) -> Option<String> {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms as i64).single().map(|d| d.format("%Y-%m-%d").to_string())
}

/// 专辑 `publishTime` 是「北京时间当日 0 点」的毫秒时间戳，按 UTC+8 固定换算，
/// 不受运行机器时区影响（否则在西半球会落到前一天）。
fn date_ymd_ms(ms: u64) -> Option<String> {
    use chrono::{FixedOffset, TimeZone};
    FixedOffset::east_opt(8 * 3600)?.timestamp_millis_opt(ms as i64).single().map(|d| d.format("%Y-%m-%d").to_string())
}

/// 「音乐百科」里拿得到、别的接口没有的三样东西。
#[derive(Debug, Default, PartialEq)]
struct WikiFacts {
    /// 官方曲风标签，可能多条（`["原声带-电视剧原声", "流行-日本流行"]`）。
    genre: Vec<String>,
    language: Option<String>,
    bpm: Option<u32>,
}

/// 从百科响应里挑出 `SONG_PLAY_ABOUT_TAB_SONG_BASIC` 那一块，按 `creativeType` 取值。
///
/// 曲风在 `resources[].uiElement.mainTitle.title`；语种和 BPM 在 `uiElement.textLinks[0].text`。
/// 别的 creative（推荐标签 / 获奖 / 影视 / 乐谱）不取。
fn parse_wiki(body: &Value) -> WikiFacts {
    let mut out = WikiFacts::default();
    let Some(blocks) = body["data"]["blocks"].as_array() else { return out };
    let Some(basic) = blocks.iter().find(|b| b.s("showType") == "SONG_PLAY_ABOUT_TAB_SONG_BASIC") else {
        return out;
    };
    for c in basic["creatives"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let ui = &c["uiElement"];
        let link = || ui["textLinks"].as_array().and_then(|a| a.first()).map(|t| t.s("text")).filter(|s| !s.is_empty());
        match c.s("creativeType").as_str() {
            "songTag" if ui["mainTitle"].s("title") == "曲风" => {
                for r in c["resources"].as_array().map(Vec::as_slice).unwrap_or_default() {
                    let t = r["uiElement"]["mainTitle"].s("title");
                    if !t.is_empty() {
                        out.genre.push(t);
                    }
                }
            }
            "language" => out.language = link(),
            "bpm" => out.bpm = link().and_then(|t| t.trim().parse::<u32>().ok()).filter(|v| *v > 0),
            _ => {}
        }
    }
    out
}

/// 拉一次百科。失败只当没有——它是补料，不能拖累下载。
async fn song_wiki(id: &str) -> Result<WikiFacts> {
    let body = eapi_post(EAPI_WIKI, EAPI_WIKI_PATH, &json!({ "songId": id }), Some(EAPI_WIKI_COOKIE)).await?;
    Ok(parse_wiki(&ok_body(body, "wiki")?))
}

/// 下载封标签前补一次歌曲详情：曲目号 / 碟号 / 发行日期 / 唱片公司 / 曲风 / 语种 / BPM / 专辑艺人。
///
/// 走**明文** `/api/song/detail`（不需要 weapi 加密）：它的 `album` 里带
/// `publishTime` / `company` / `size`，歌曲对象带 `no` / `disc` / `alias`。
/// 曲风 / 语种 / BPM 另走 eapi 的「音乐百科」，明文的详情接口里没有这三样。
/// 任何一项失败只当没有，不影响下载。
pub async fn meta(info: &MusicInfo) -> Result<Option<MusicMeta>> {
    let id = info.meta.song_id.clone();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Ok(None);
    }
    let url = format!("https://music.163.com/api/song/detail?ids=%5B{id}%5D");
    // 详情（曲目号/碟号/发行日期/公司/专辑艺人）和百科（曲风/语种/BPM）是两个接口，并发拉。
    let (body, wiki) = futures::join!(
        get_json(&url, &[("Referer", "https://music.163.com/"), ("Cookie", "appver=2.0.2")]),
        song_wiki(&id),
    );
    let body = body?;
    if let Some(code) = body.get("code").and_then(Value::as_i64) {
        if code != 200 {
            bail!("wy meta: code {code}");
        }
    }
    let Some(song) = body["songs"].as_array().and_then(|a| a.first()) else { return Ok(None) };
    let al = &song["album"];
    let mut m = MusicMeta::default();
    m.album_name = al.s("name");
    m.pic_url = Some(https(&al.s("picUrl"))).filter(|s| !s.is_empty());
    m.track = Some(song.u("no")).filter(|v| *v > 0).map(|v| v as u32);
    m.disc = song.s("disc").parse::<u32>().ok().filter(|v| *v > 0);
    m.track_total = Some(al.u("size")).filter(|v| *v > 0).map(|v| v as u32);
    m.date = Some(al.u("publishTime")).filter(|v| *v > 0).and_then(date_ymd_ms);
    m.label = Some(al.s("company")).filter(|s| !s.is_empty());
    m.album_artist = al["artists"]
        .get(0)
        .map(|a| a.s("name"))
        .filter(|s| !s.is_empty())
        .or_else(|| Some(al["artist"].s("name")).filter(|s| !s.is_empty()));
    m.subtitle = ["tns", "alia", "alias"]
        .iter()
        .find_map(|k| song[*k].as_array().and_then(|a| a.first()).map(|v| v.as_str().unwrap_or_default().to_string()))
        .filter(|s| !s.is_empty());
    // 曲风 / 语种 / BPM 只有百科接口有。原来 `genre` 取自 `equalizers`，那是等化器
    // 推荐标签，不是曲风，写进 TCON 就是错数据，所以不再兜底。
    if let Ok(w) = wiki {
        if !w.genre.is_empty() {
            m.genre = Some(w.genre.join(" / "));
        }
        m.language = w.language;
        m.bpm = w.bpm;
    }
    Ok(Some(m))
}

/// Playlist cards. Empty `tag_id` means all. `page` starts at 1. 30 per page.
pub async fn songlist_list(sort_id: &str, tag_id: &str, page: u32) -> Result<SongListPage> {
    let page = page.max(1);
    let data = json!({
        "cat": if tag_id.is_empty() { "全部" } else { tag_id },
        "order": if sort_id.is_empty() { "hot" } else { sort_id },
        "limit": SONGLIST_LIMIT,
        "offset": SONGLIST_LIMIT * (page - 1),
        "total": true,
    });
    let body = retry(3, || async { ok_body(weapi_post("/playlist/list", &data).await?, "playlist list") }).await?;
    let list = body["playlists"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| SongListItem {
                    id: p.s("id"),
                    name: p.s("name"),
                    img: https(&p.s("coverImgUrl")),
                    author: p["creator"].s("nickname"),
                    play_count: format_play_count(p.u("playCount")),
                    desc: Some(p.s("description")).filter(|s| !s.is_empty()),
                    total: p.get("trackCount").map(|_| p.u("trackCount")),
                    time: Some(p.u("createTime")).filter(|t| *t > 0).and_then(date_ymd),
                    source: SOURCE.into(),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(SongListPage { list, total: body.u("total"), page, limit: SONGLIST_LIMIT, source: SOURCE.into() })
}

static LINK_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^.+(?:\?|&)id=(\d+)(?:&.*$|#.*$|$)").expect("regex"));
static LINK_ID2: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^.+/playlist/(\d+)/\d+/.+$").expect("regex"));

fn id_from_link(url: &str) -> Option<String> {
    LINK_ID.captures(url).or_else(|| LINK_ID2.captures(url)).map(|c| c[1].to_string())
}

/// LX `getListId`: plain id, share link (short links are followed), or `link###MUSIC_U-token`.
async fn resolve_list_id(raw: &str) -> Result<(String, Option<String>)> {
    let (id, cookie) = match raw.split_once("###") {
        Some((id, token)) => (id.trim(), Some(format!("MUSIC_U={token}"))),
        None => (raw.trim(), None),
    };
    if !id.contains(['?', '&', ':', '/']) {
        return Ok((id.to_string(), cookie));
    }
    if let Some(id) = id_from_link(id) {
        return Ok((id, cookie));
    }
    let resp = client().get(id).send().await.with_context(|| format!("wy playlist link {id}"))?;
    let final_url = resp.url().to_string();
    let id = id_from_link(&final_url).with_context(|| format!("wy: no playlist id in {final_url}"))?;
    Ok((id, cookie))
}

/// Playlist detail with its songs, 1000 per page. `id` may also be a share link.
pub async fn songlist_detail(id: &str, page: u32) -> Result<SongListDetail> {
    let page = page.max(1);
    let (id, cookie) = resolve_list_id(id).await?;
    let body = playlist_raw(&id, true, cookie.as_deref()).await?;
    let limit = SONGLIST_DETAIL_LIMIT as usize;
    let start = (page as usize - 1) * limit;
    let list = playlist_songs(&body, start, start + limit).await?;
    let pl = &body["playlist"];
    Ok(SongListDetail {
        list,
        page,
        limit: SONGLIST_DETAIL_LIMIT,
        total: pl["trackIds"].as_array().map_or(0, |a| a.len()) as u64,
        source: SOURCE.into(),
        info: SongListInfo {
            name: pl.s("name"),
            img: https(&pl.s("coverImgUrl")),
            desc: Some(pl.s("description")).filter(|s| !s.is_empty()),
            author: pl["creator"].s("nickname"),
            play_count: format_play_count(pl.u("playCount")),
        },
    })
}

// ---------------------------------------------------------------- album / artist detail

/// Album detail by real album id. `/api/v1/album/{id}` answers with lyric-format
/// songs (`al`/`ar`) and survives the -462 rate limit that `/api/album/{id}` hits,
/// so it goes first; the legacy endpoint (song ids -> `song_details`) is the fallback.
pub async fn album_detail(id: &str, _page: u32) -> Result<SongListDetail> {
    let headers = [("Referer", "https://music.163.com/"), ("Cookie", "appver=2.0.2")];
    let v1 = format!("https://music.163.com/api/v1/album/{id}");
    if let Ok(body) = get_json(&v1, &headers).await {
        if body.u("code") == 200 {
            let al = &body["album"];
            let raw = body["songs"].as_array().cloned().unwrap_or_default();
            let list: Vec<MusicInfo> =
                raw.iter().filter_map(|s| to_music_info(s, None)).collect();
            if !list.is_empty() {
                let cover = list
                    .iter()
                    .find_map(|m| m.meta.pic_url.clone())
                    .unwrap_or_default();
                return Ok(SongListDetail {
                    page: 1,
                    limit: list.len() as u32 + 1,
                    total: list.len() as u64,
                    list,
                    source: SOURCE.into(),
                    info: SongListInfo {
                        name: al.s("name"),
                        img: cover,
                        desc: Some(al.s("description")).filter(|s| !s.is_empty()),
                        author: al["artist"].s("name"),
                        play_count: String::new(),
                    },
                });
            }
        }
    }
    let url = format!("https://music.163.com/api/album/{id}");
    let body = get_json(&url, &headers).await.context("wy album detail")?;
    if body.u("code") != 200 {
        bail!("wy album {id}: code {}", body["code"]);
    }
    let al = &body["album"];
    let ids: Vec<String> = body["songs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| s.s("id"))
        .filter(|s| !s.is_empty())
        .collect();
    let list = song_details(&ids).await?;
    Ok(SongListDetail {
        page: 1,
        limit: list.len() as u32 + 1,
        total: ids.len() as u64,
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name: al.s("name"),
            img: https(&al.s("picUrl")),
            desc: Some(al.s("description")).filter(|s| !s.is_empty()),
            author: al["artist"].s("name"),
            play_count: String::new(),
        },
    })
}

/// Artist hot songs by real artist id. The public endpoint only exposes the
/// curated hot list, so this is not the full discography.
pub async fn artist_detail(id: &str, _page: u32) -> Result<SongListDetail> {
    let url = format!("https://music.163.com/api/artist/{id}");
    let body = get_json(&url, &[("Referer", "https://music.163.com/"), ("Cookie", "appver=2.0.2")])
        .await
        .context("wy artist detail")?;
    if body.u("code") != 200 {
        bail!("wy artist {id}: code {}", body["code"]);
    }
    let ar = &body["artist"];
    let ids: Vec<String> = body["hotSongs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| s.s("id"))
        .filter(|s| !s.is_empty())
        .collect();
    let total = ids.len() as u64;
    let list = song_details(&ids).await?;
    Ok(SongListDetail {
        page: 1,
        limit: list.len() as u32 + 1,
        total,
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name: ar.s("name"),
            img: https(&ar.s("picUrl")),
            desc: Some(ar.s("briefDesc")).filter(|s| !s.is_empty()),
            author: "热门歌曲".into(),
            play_count: String::new(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize() {
        let u = "http://p2.music.126.net/RfguLkQJ8aMVkiIaxdy70Q==/109951170483263672.jpg";
        assert_eq!(resize_pic(u, 600), "https://p2.music.126.net/RfguLkQJ8aMVkiIaxdy70Q==/109951170483263672.jpg?param=600y600");
        assert_eq!(resize_pic(&format!("{u}?param=200y200"), 300), resize_pic(u, 300));
        assert_eq!(resize_pic("https://y.qq.com/a.jpg", 600), "https://y.qq.com/a.jpg");
    }

    #[test]
    fn link_ids() {
        assert_eq!(id_from_link("https://music.163.com/#/playlist?id=3778678").as_deref(), Some("3778678"));
        assert_eq!(id_from_link("https://music.163.com/playlist?id=123&userid=9").as_deref(), Some("123"));
        assert_eq!(id_from_link("https://y.music.163.com/m/playlist/123/456/x").as_deref(), Some("123"));
    }

    /// 「音乐百科」的真实形状（《恋人》李荣浩 2600493765，2026-12-24 实测，删掉无关块）。
    fn wiki_sample() -> Value {
        json!({
            "code": 200,
            "data": { "blocks": [
                { "showType": "MUSIC_MEMORY_MULTI_TWO_GRID", "creatives": [] },
                { "showType": "SONG_PLAY_ABOUT_TAB_SONG_BASIC", "creatives": [
                    { "creativeType": "songTag", "uiElement": { "mainTitle": { "title": "曲风" } },
                      "resources": [
                        { "resourceType": "melody_style", "uiElement": { "mainTitle": { "title": "流行-华语流行" } } }
                      ] },
                    { "creativeType": "songBizTag", "uiElement": { "mainTitle": { "title": "推荐标签" } },
                      "resources": [ { "uiElement": { "mainTitle": { "title": "思念" } } } ] },
                    { "creativeType": "language", "uiElement": {
                        "mainTitle": { "title": "语种" }, "textLinks": [ { "text": "国语" } ] }, "resources": [] },
                    { "creativeType": "bpm", "uiElement": {
                        "mainTitle": { "title": "BPM" }, "textLinks": [ { "text": "69" } ] }, "resources": [] }
                ] }
            ] }
        })
    }

    #[test]
    fn wiki_gives_genre_language_bpm() {
        let w = parse_wiki(&wiki_sample());
        assert_eq!(w.genre, vec!["流行-华语流行".to_string()]);
        assert_eq!(w.language.as_deref(), Some("国语"));
        assert_eq!(w.bpm, Some(69));
    }

    #[test]
    fn wiki_multi_genre_and_missing_parts() {
        let mut body = wiki_sample();
        // 两条曲风（《Lemon》就是「原声带-电视剧原声 / 流行-日本流行」）；BPM 被摘掉后不该瞎补。
        let creatives = body["data"]["blocks"][1]["creatives"].as_array_mut().unwrap();
        creatives[0]["resources"] = json!([
            { "uiElement": { "mainTitle": { "title": "原声带-电视剧原声" } } },
            { "uiElement": { "mainTitle": { "title": "流行-日本流行" } } }
        ]);
        creatives[3]["uiElement"]["textLinks"] = json!([ { "text": "" } ]);
        let w = parse_wiki(&body);
        assert_eq!(w.genre.join(" / "), "原声带-电视剧原声 / 流行-日本流行");
        assert_eq!(w.bpm, None);
    }

    #[test]
    fn wiki_unexpected_shape_is_empty() {
        let w = parse_wiki(&json!({ "code": 200, "data": { "blocks": [] } }));
        assert_eq!(w, WikiFacts::default());
    }
}
