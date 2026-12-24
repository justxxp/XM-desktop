//! 酷狗 Kugou adapter. Ported from LX Music `src/renderer/utils/musicSdk/kg` (Apache-2.0).
//!
//! Every platform crate exposes exactly these functions; `lx-service` dispatches to them.
//!
//! Song ids follow LX v2 for kg: `MusicInfo.id` is `{audio_id}_{hash}` (not `kg_{audio_id}`),
//! `meta.song_id` is the audio id, `meta.hash` the 128k hash, and every quality carries its own hash.

mod lyric;
mod privilege;
mod songlist;

use lx_core::http::{get_json, post_json, ValueExt};
use lx_core::regex::Regex;
use lx_core::util::{decode_name, format_play_time, join_singers, md5_hex, now_ms, size_format};
use lx_core::*;
use std::collections::HashSet;
use std::future::Future;
use std::sync::LazyLock;

pub use lyric::{decode_krc, parse_krc};

pub const SOURCE: &str = "kg";

/// Headers the Kugou PC client sends to lyrics.kugou.com / media.store.kugou.com.
pub(crate) const KG_HEADERS: [(&str, &str); 3] = [
    ("KG-RC", "1"),
    ("KG-THash", "expand_search_manager.cpp:852736169:451"),
    ("User-Agent", "KuGou2012-9020-ExpandSearchManager"),
];

/// Size used when filling a `{size}` placeholder; the CDN serves any size, the UI resizes later.
const COVER_SIZE: &str = "480";

/// Runs `f` up to `n` times, returning the first success or the last error.
pub(crate) async fn retry<T, F, Fut>(n: usize, mut f: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut last = None;
    for _ in 0..n.max(1) {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("no attempt made")))
}

/// Cover URL with `{size}` filled in; `None` when empty.
pub(crate) fn cover(url: &str) -> Option<String> {
    let url = url.trim();
    (!url.is_empty()).then(|| url.replace("{size}", COVER_SIZE))
}

/// One quality: LX type, file size in bytes, file hash.
pub(crate) struct Quality(pub &'static str, pub u64, pub String);

pub(crate) struct RawSong {
    pub song_id: String,
    pub hash: String,
    pub name: String,
    pub singer: String,
    pub album: String,
    pub album_id: String,
    pub album_audio_id: String,
    pub secs: u64,
    pub pic: Option<String>,
}

/// Builds an LX v2 kg `MusicInfo`; qualities with size 0 are skipped as in LX.
pub(crate) fn song(r: RawSong, qualities: impl IntoIterator<Item = Quality>) -> MusicInfo {
    let non_empty = |s: String| (!s.is_empty() && s != "0").then_some(s);
    let mut m = MusicInfo::online(SOURCE, r.song_id.clone(), decode_name(&r.name), decode_name(&r.singer));
    m.id = format!("{}_{}", r.song_id, r.hash);
    m.interval = Some(format_play_time(r.secs));
    m.meta.album_name = decode_name(&r.album);
    m.meta.album_id = non_empty(r.album_id);
    m.meta.album_audio_id = non_empty(r.album_audio_id);
    m.meta.hash = Some(r.hash);
    m.meta.pic_url = r.pic;
    for Quality(ty, size, hash) in qualities {
        if size > 0 {
            m.push_quality(ty, Some(size_format(size)), Some(hash));
        }
    }
    m
}

/// Kugou request signature (LX `signatureParams`): md5(key + sorted `k=v` pairs + key).
fn signature(params: &[(&str, &str)], key: &str) -> String {
    let mut pairs: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    md5_hex(format!("{key}{}{key}", pairs.concat()))
}

fn query(params: &[(&str, &str)]) -> String {
    params.iter().map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect::<Vec<_>>().join("&")
}

/// Keys of the JSON object at `path` inside `text`, in document order
/// (`serde_json::Map` sorts keys, but kg tag groups are ordered by position).
pub(crate) fn ordered_keys(text: &str, path: &[&str]) -> Vec<String> {
    use lx_core::serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
    struct Seek<'a>(&'a [&'a str]);
    impl<'de> DeserializeSeed<'de> for Seek<'_> {
        type Value = Vec<String>;
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_map(self)
        }
    }
    impl<'de> Visitor<'de> for Seek<'_> {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(k) = map.next_key::<String>()? {
                match self.0.split_first() {
                    None => {
                        map.next_value::<IgnoredAny>()?;
                        out.push(k);
                    }
                    Some((head, rest)) if *head == k => out = map.next_value_seed(Seek(rest))?,
                    Some(_) => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok(out)
        }
    }
    let mut de = serde_json::Deserializer::from_str(text.trim().trim_start_matches('\u{feff}'));
    Seek(path).deserialize(&mut de).unwrap_or_default()
}

/// Entries of `obj` (which sits at `path` in `text`) in document order.
pub(crate) fn ordered_entries<'a>(text: &str, path: &[&str], obj: &'a Value) -> Vec<(String, &'a Value)> {
    let Some(map) = obj.as_object() else { return vec![] };
    let mut keys = ordered_keys(text, path);
    if keys.len() != map.len() {
        keys = map.keys().cloned().collect();
    }
    keys.into_iter().filter_map(|k| map.get(&k).map(|v| (k, v))).collect()
}

// ---------------------------------------------------------------- search

/// One search hit (same shape from `complexsearch` and `song_search_v2`).
fn search_item(item: &Value) -> MusicInfo {
    let suffix = item.s("Suffix");
    let name = if suffix.is_empty() { item.s("OriSongName") } else { format!("{} {suffix}", item.s("OriSongName")) };
    let singers = item["Singers"].as_array().into_iter().flatten().map(|s| s.s("name"));
    let q = |ty, size: &str, hash: &str| Quality(ty, item.u(size), item.s(hash));
    song(
        RawSong {
            song_id: item.s("Audioid"),
            hash: item.s("FileHash"),
            name,
            singer: join_singers(singers),
            album: item.s("AlbumName"),
            album_id: item.s("AlbumID"),
            album_audio_id: item.s("MixSongID"),
            secs: item.u("Duration"),
            pic: cover(&item.s("Image")),
        },
        [
            q("128k", "FileSize", "FileHash"),
            q("320k", "HQFileSize", "HQFileHash"),
            q("flac", "SQFileSize", "SQFileHash"),
            q("flac24bit", "ResFileSize", "ResFileHash"),
        ],
    )
}

/// The search endpoint kugou.com's own web player uses. Same item schema as LX's
/// `song_search_v2`, which returns empty lists for many (e.g. overseas) clients.
async fn search_web(keyword: &str, page: u32, limit: u32) -> Result<Value> {
    let (t, page, limit) = (now_ms().to_string(), page.to_string(), limit.to_string());
    let params: [(&str, &str); 19] = [
        ("srcappid", "2919"),
        ("clientver", "1000"),
        ("clienttime", &t),
        ("mid", &t),
        ("uuid", &t),
        ("dfid", "-"),
        ("keyword", keyword),
        ("page", &page),
        ("pagesize", &limit),
        ("bitrate", "0"),
        ("isfuzzy", "0"),
        ("inputtype", "0"),
        ("platform", "WebFilter"),
        ("userid", "0"),
        ("iscorrection", "1"),
        ("privilege_filter", "0"),
        ("filter", "10"),
        ("token", ""),
        ("appid", "1014"),
    ];
    let sign = signature(&params, "NVPh5oo715z5DIWAeQlhMDsWXXQV4hwt");
    let url = format!("https://complexsearch.kugou.com/v2/search/song?{}&signature={sign}", query(&params));
    let body = get_json(&url, &[("Referer", "https://www.kugou.com/")]).await?;
    if body.get("error_code").and_then(Value::as_i64) != Some(0) {
        bail!("complexsearch error {} {}", body.s("error_code"), body.s("error_msg"));
    }
    Ok(body["data"].clone())
}

/// LX `musicSearch`.
async fn search_v2(keyword: &str, page: u32, limit: u32) -> Result<Value> {
    let url = format!(
        "http://songsearch.kugou.com/song_search_v2?platform=AndroidFilter&iscorrection=1&keyword={}&hifiquality=0&pagesize={limit}&PrivilegeFilter=0&page={page}",
        urlencoding::encode(keyword)
    );
    let body = get_json(&url, &[]).await?;
    if body.get("error_code").and_then(Value::as_i64) != Some(0) {
        bail!("song_search_v2 error {}", body.s("error_code"));
    }
    Ok(body["data"].clone())
}

/// Catalogue search — artists / albums / playlists.
///
/// Goes through `gateway.kugou.com/v1/search/{author|album|special}` which
/// needs the Android signature (`seed + sorted(k=v) + body + seed` MD5) plus
/// the `x-router` header, same scheme as the privilege lookup below.
pub async fn search_catalog(keyword: &str, kind: &str, page: u32, limit: u32) -> Result<CatalogResult> {
    let path = match kind {
        "artist" => "author",
        "album" => "album",
        "playlist" => "special",
        other => bail!("kg catalogue: unknown kind `{other}`"),
    };
    let page = page.max(1);
    let limit = limit.clamp(1, 100);
    let time = (now_ms() / 1000).to_string();
    let (page_s, limit_s) = (page.to_string(), limit.to_string());
    let params: [(&str, &str); 11] = [
        ("appid", "1005"),
        ("clientver", "20489"),
        ("clienttime", &time),
        ("mid", "0"),
        ("dfid", "-"),
        ("uuid", "-"),
        ("keyword", keyword),
        ("page", &page_s),
        ("pagesize", &limit_s),
        ("platform", "AndroidFilter"),
        ("iscorrection", "1"),
    ];
    let sign = signature(&params, "OIlwieks28dk2k092lksi2UIkp");
    let url = format!("https://gateway.kugou.com/v1/search/{path}?{}&signature={sign}", query(&params));
    let body = get_json(
        &url,
        &[
            ("x-router", "complexsearch.kugou.com"),
            ("kg-rc", "1"),
            ("mid", "0"),
            ("dfid", "-"),
            ("clienttime", &time),
            ("User-Agent", "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi"),
        ],
    )
    .await
    .context("kg catalogue")?;
    if body.get("error_code").and_then(Value::as_i64).unwrap_or(0) != 0 {
        bail!("kg catalogue: error_code {}", body.s("error_code"));
    }
    let data = &body["data"];
    let mut list = Vec::new();
    for row in data["lists"].as_array().into_iter().flatten() {
        let (id, name, creator, cover, count) = match path {
            "author" => (
                row.s("AuthorId"),
                row.s("AuthorName"),
                String::new(),
                row.s("Avatar"),
                row.u("AudioCount"),
            ),
            "album" => (
                row.s("albumid"),
                row.s("albumname"),
                row.s("singer"),
                row.s("img"),
                row.u("songcount"),
            ),
            _ => (
                row.s("specialid"),
                row.s("specialname"),
                row.s("nickname"),
                row.s("img"),
                row.u("song_count"),
            ),
        };
        if id.is_empty() || id == "0" || name.is_empty() {
            continue;
        }
        let cover = if cover.starts_with("http") { cover.replacen("http://", "https://", 1) } else { String::new() };
        let mut parts: Vec<String> = Vec::new();
        if !creator.is_empty() {
            parts.push(creator.clone());
        }
        if count > 0 {
            parts.push(format!("{count} 首"));
        }
        list.push(CatalogItem {
            id,
            name,
            kind: kind.into(),
            source: SOURCE.into(),
            cover: (!cover.is_empty()).then_some(cover),
            creator: (!creator.is_empty()).then_some(creator),
            count: (count > 0).then_some(count),
            subtitle: parts.join(" · "),
        });
    }
    let total = data.u("total");
    Ok(CatalogResult { all_page: (total as f64 / limit as f64).ceil() as u32, list, total })
}

/// Song search. `page` starts at 1.
pub async fn search(keyword: &str, page: u32, limit: u32) -> Result<SearchResult> {
    let (page, limit) = (page.max(1), if limit == 0 { 30 } else { limit });
    let has_hits = |d: &Value| d["lists"].as_array().is_some_and(|l| !l.is_empty());
    let (mut empty, mut err) = (None, None);
    let mut data = None;
    for attempt in 0..2 {
        let res =
            if attempt == 0 { search_web(keyword, page, limit).await } else { search_v2(keyword, page, limit).await };
        match res {
            Ok(d) if has_hits(&d) => {
                data = Some(d);
                break;
            }
            Ok(d) => empty = Some(d),
            Err(e) => err = Some(e),
        }
    }
    let data = match data.or(empty) {
        Some(d) => d,
        None => return Err(err.unwrap_or_else(|| anyhow!("no response")).context("kg search")),
    };

    let mut seen = HashSet::new();
    let mut list = Vec::new();
    for item in data["lists"].as_array().into_iter().flatten() {
        let children = item["Grp"].as_array().into_iter().flatten();
        for it in std::iter::once(item).chain(children) {
            if seen.insert(format!("{}{}", it.s("Audioid"), it.s("FileHash"))) {
                list.push(search_item(it));
            }
        }
    }
    // 搜索接口只给四档，母带/全景声要再问一次特权接口（失败就算了）
    privilege::enrich(&mut list).await;
    let total = data.u("total");
    Ok(SearchResult { list, all_page: total.div_ceil(limit as u64) as u32, total, limit, source: SOURCE.into() })
}

/// Search box suggestions (LX `tipSearch.js`; not wired in LX's kg/index.js but works).
pub async fn tip_search(keyword: &str) -> Result<Vec<String>> {
    if keyword.trim().is_empty() {
        return Ok(vec![]);
    }
    let url =
        format!("https://searchtip.kugou.com/getSearchTip?MusicTipCount=10&keyword={}", urlencoding::encode(keyword));
    let body = get_json(&url, &[("Referer", "https://www.kugou.com/")]).await.context("kg tip search")?;
    Ok(body["data"][0]["RecordDatas"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| decode_name(&r.s("HintInfo")))
        .filter(|s| !s.is_empty())
        .collect())
}

/// Hot search keywords (all tabs of the app's hot list, de-duplicated).
pub async fn hot_search() -> Result<Vec<String>> {
    let hdrs = [
        ("dfid", "1ssiv93oVqMp27cirf2CvoF1"),
        ("mid", "156798703528610303473757548878786007104"),
        ("clienttime", "1584257267"),
        ("x-router", "msearch.kugou.com"),
        ("User-Agent", "Android9-AndroidPhone-10020-130-0-searchrecommendprotocol-wifi"),
        ("kg-rc", "1"),
    ];
    let url = "http://gateway.kugou.com/api/v3/search/hot_tab?signature=ee44edb9d7155821412d220bcaf509dd&appid=1005&clientver=10026&plat=0";
    let body = retry(3, || async {
        let b = get_json(url, &hdrs).await?;
        if b.get("errcode").and_then(Value::as_i64) != Some(0) {
            bail!("hot_tab errcode {}", b.s("errcode"));
        }
        Ok(b)
    })
    .await
    .context("kg hot search")?;
    let mut seen = HashSet::new();
    Ok(body["data"]["list"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|tab| tab["keywords"].as_array().into_iter().flatten())
        .map(|k| decode_name(&k.s("keyword")))
        .filter(|k| !k.is_empty() && seen.insert(k.clone()))
        .collect())
}

/// Lyrics for a song from this platform.
pub async fn lyric(info: &MusicInfo) -> Result<LyricInfo> {
    lyric::get_lyric(info).await
}

/// 下载封标签前补一次详情（`play/getdata`）：`authors` 里是「词：xx 曲：xx」，
/// 另外还有专辑名与时长。接口要 `kg_mid` cookie，值用 hash 的 md5 凑一个合法 mid。
pub async fn meta(info: &MusicInfo) -> Result<Option<MusicMeta>> {
    let m = &info.meta;
    let hash = m
        .hash
        .clone()
        .or_else(|| Some(m.song_id.clone()).filter(|s| s.len() == 32))
        .filter(|s| !s.is_empty());
    let Some(hash) = hash else { return Ok(None) };
    let mid = md5_hex(hash.as_bytes());
    let url = format!(
        "https://wwwapi.kugou.com/yy/index.php?r=play/getdata&hash={hash}&album_id={}&dfid=-&mid={mid}&platid=4",
        m.album_id.clone().unwrap_or_default()
    );
    let cookie = format!("kg_mid={mid}");
    let body = get_json(&url, &[("Cookie", cookie.as_str()), ("Referer", "https://www.kugou.com/")]).await.context("kg meta")?;
    if body.get("err_code").and_then(Value::as_i64).unwrap_or(0) != 0 {
        bail!("kg meta: err_code {}", body.s("err_code"));
    }
    let data = &body["data"];
    if data.is_null() {
        return Ok(None);
    }
    let mut out = MusicMeta::default();
    out.album_name = decode_name(&data.s("album_name"));
    // `authors` 形如「词：方文山 曲：周杰伦 编：钟兴民」，按标签拆成作词/作曲
    let authors = decode_name(&data.s("authors"));
    for part in authors.split(['；', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        let Some((tag, name)) = part.split_once(['：', ':']) else { continue };
        let name = name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let tag = tag.trim();
        if tag.contains('词') && out.lyricist.is_none() {
            out.lyricist = Some(name);
        } else if tag.contains('曲') && out.composer.is_none() {
            out.composer = Some(name);
        }
    }
    if out.album_name.is_empty() && out.lyricist.is_none() && out.composer.is_none() {
        return Ok(None);
    }
    Ok(Some(out))
}

/// Cover URL when `info.meta.pic_url` is empty (LX `pic.js`).
pub async fn pic(info: &MusicInfo) -> Result<Option<String>> {
    if let Some(url) = info.meta.pic_url.as_ref().filter(|u| !u.is_empty()) {
        return Ok(Some(url.clone()));
    }
    let m = &info.meta;
    // Old LX lists stored the hash as songmid; the album audio id is the better key then.
    let album_audio_id =
        if m.song_id.len() == 32 { m.album_audio_id.clone().unwrap_or_default() } else { m.song_id.clone() };
    let body = json!({
        "appid": 1001, "area_code": "1", "behavior": "play", "clientver": "9020",
        "need_hash_offset": 1, "relate": 1, "token": "", "userid": 2626431536u64, "vip": 1,
        "resource": [{
            "album_audio_id": album_audio_id,
            "album_id": m.album_id.clone().unwrap_or_default(),
            "hash": m.hash.clone().unwrap_or_default(),
            "id": 0,
            "name": format!("{} - {}.mp3", info.singer, info.name),
            "type": "audio",
        }],
    });
    let res =
        post_json("http://media.store.kugou.com/v1/get_res_privilege", &body, &KG_HEADERS).await.context("kg pic")?;
    if res.get("error_code").and_then(Value::as_i64) != Some(0) {
        bail!("kg pic: error {}", res.s("error_code"));
    }
    let info = &res["data"][0]["info"];
    let image = info.s("image");
    // imgsize lists the sizes largest first (480 today).
    let size = match info["imgsize"].get(0) {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => COVER_SIZE.into(),
    };
    Ok(Some(image.replace("{size}", &size)).filter(|u| !u.is_empty()))
}

// ---------------------------------------------------------------- leaderboards

/// LX's built-in chart list, used when the live chart list can't be fetched.
const BOARDS: [(&str, &str); 51] = [
    ("8888", "TOP500"),
    ("6666", "飙升榜"),
    ("59703", "蜂鸟流行音乐榜"),
    ("52144", "抖音热歌榜"),
    ("52767", "快手热歌榜"),
    ("24971", "DJ热歌榜"),
    ("23784", "网络红歌榜"),
    ("44412", "说唱先锋榜"),
    ("31308", "内地榜"),
    ("33160", "电音榜"),
    ("31313", "香港地区榜"),
    ("51341", "民谣榜"),
    ("54848", "台湾地区榜"),
    ("31310", "欧美榜"),
    ("33162", "ACG新歌榜"),
    ("31311", "韩国榜"),
    ("31312", "日本榜"),
    ("49225", "80后热歌榜"),
    ("49223", "90后热歌榜"),
    ("49224", "00后热歌榜"),
    ("33165", "粤语金曲榜"),
    ("33166", "欧美金曲榜"),
    ("33163", "影视金曲榜"),
    ("51340", "伤感榜"),
    ("35811", "会员专享榜"),
    ("37361", "雷达榜"),
    ("21101", "分享榜"),
    ("46910", "综艺新歌榜"),
    ("30972", "酷狗音乐人原创榜"),
    ("60170", "闽南语榜"),
    ("65234", "儿歌榜"),
    ("4681", "美国BillBoard榜"),
    ("25028", "Beatport电子舞曲榜"),
    ("4680", "英国单曲榜"),
    ("38623", "韩国Melon音乐榜"),
    ("42807", "joox本地热歌榜"),
    ("36107", "小语种热歌榜"),
    ("4673", "日本公信榜"),
    ("46868", "日本SPACE SHOWER榜"),
    ("42808", "KKBOX风云榜"),
    ("60171", "越南语榜"),
    ("60172", "泰语榜"),
    ("59895", "R&B榜"),
    ("59896", "摇滚榜"),
    ("59897", "爵士榜"),
    ("59898", "乡村音乐榜"),
    ("59900", "纯音乐榜"),
    ("59899", "古典榜"),
    ("22603", "5sing音乐榜"),
    ("21335", "繁星音乐榜"),
    ("33161", "古风新歌榜"),
];

fn board(bangid: String, name: String, pic: Option<String>) -> BoardItem {
    BoardItem { id: format!("{SOURCE}__{bangid}"), name, bangid, pic }
}

/// All charts. Uses the live chart list (one request, with covers) — LX's own disabled
/// `filterBoardsData` path — and falls back to LX's static list without covers.
pub async fn leaderboards() -> Result<Vec<BoardItem>> {
    let url = "http://mobilecdnbj.kugou.com/api/v5/rank/list?version=9108&plat=0&showtype=2&parentid=0&apiver=6&area_code=1&withsong=0";
    let live = get_json(url, &[]).await.ok().filter(|b| b.u("errcode") == 0).map(|b| {
        b["data"]["info"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r.u("isvol") == 1)
            .map(|r| board(r.s("rankid"), decode_name(&r.s("rankname")), cover(&r.s("imgurl"))))
            .collect::<Vec<_>>()
    });
    Ok(match live {
        Some(list) if !list.is_empty() => list,
        _ => BOARDS.iter().map(|(id, name)| board(id.to_string(), name.to_string(), None)).collect(),
    })
}

/// Songs of one chart, 100 per page. `page` starts at 1.
pub async fn leaderboard_list(bangid: &str, page: u32) -> Result<BoardListResult> {
    const LIMIT: u32 = 100;
    let page = page.max(1);
    let bangid = bangid.trim_start_matches("kg__");
    let url = format!(
        "http://mobilecdnbj.kugou.com/api/v3/rank/song?version=9108&ranktype=1&plat=0&pagesize={LIMIT}&area_code=1&page={page}&rankid={bangid}&with_res_tag=0&show_portrait_mv=1"
    );
    let body = retry(3, || async {
        let b = get_json(&url, &[]).await?;
        if b.get("errcode").and_then(Value::as_i64) != Some(0) {
            bail!("rank/song errcode {}", b.s("errcode"));
        }
        Ok(b)
    })
    .await
    .with_context(|| format!("kg leaderboard {bangid}"))?;
    let data = &body["data"];
    let list = data["info"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let singers = item["authors"].as_array().into_iter().flatten().map(|a| a.s("author_name"));
            let pic = [item.s("album_sizable_cover"), item["trans_param"].s("union_cover")]
                .into_iter()
                .find_map(|u| cover(&u));
            let q = |ty, size: &str, hash: &str| Quality(ty, item.u(size), item.s(hash));
            song(
                RawSong {
                    song_id: item.s("audio_id"),
                    hash: item.s("hash"),
                    name: item.s("songname"),
                    singer: join_singers(singers),
                    album: item.s("remark"),
                    album_id: item.s("album_id"),
                    album_audio_id: item.s("album_audio_id"),
                    secs: item.u("duration"),
                    pic,
                },
                [
                    q("128k", "filesize", "hash"),
                    q("320k", "320filesize", "320hash"),
                    q("flac", "sqfilesize", "sqhash"),
                    q("flac24bit", "filesize_high", "hash_high"),
                ],
            )
        })
        .collect();
    Ok(BoardListResult { list, total: data.u("total"), limit: LIMIT, page, source: SOURCE.into() })
}

// ---------------------------------------------------------------- playlists

/// Sort options of the playlist square (推荐 / 最热 / 最新 / 热藏 / 飙升).
pub fn songlist_sorts() -> Vec<SongListSort> {
    songlist::sorts()
}

/// Tag groups of the playlist square.
pub async fn songlist_tags() -> Result<TagsResult> {
    songlist::tags().await
}

/// Playlist cards (20 per page). Empty `tag_id` means all. `page` starts at 1.
pub async fn songlist_list(sort_id: &str, tag_id: &str, page: u32) -> Result<SongListPage> {
    songlist::list(sort_id, tag_id, page).await
}

/// Playlist detail with all its songs at once (LX ignores `page`).
/// `id` is `id_<specialid>` as returned in `SongListItem.id`.
pub async fn songlist_detail(id: &str, page: u32) -> Result<SongListDetail> {
    songlist::detail(id, page).await
}

static SIZE_SEG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https?://([^/]+\.(?:kugou|kgimg)\.com/(?:[^/]+/)*?)\d{2,4}(/\d{8}/)").expect("regex")
});

/// Rewrites a Kugou cover URL to `px`×`px`. Kugou's image CDNs (imge/c1/singerimg) serve any
/// square size via the `{size}` slot or the size path segment before the date folder, and all
/// of them answer on https, so the result is upgraded to https. Other URLs are returned unchanged.
pub fn resize_pic(url: &str, px: u32) -> String {
    let is_kg = |u: &str| u.split('/').nth(2).is_some_and(|h| h.ends_with(".kugou.com") || h.ends_with(".kgimg.com"));
    if url.contains("{size}") {
        let out = url.replace("{size}", &px.to_string());
        return if is_kg(&out) { out.replacen("http://", "https://", 1) } else { out };
    }
    if SIZE_SEG_RE.is_match(url) {
        return SIZE_SEG_RE.replace(url, format!("https://${{1}}{px}${{2}}")).into_owned();
    }
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizes_covers() {
        assert_eq!(
            resize_pic("http://imge.kugou.com/stdmusic/{size}/20261127/a.jpg", 600),
            "https://imge.kugou.com/stdmusic/600/20261127/a.jpg"
        );
        assert_eq!(
            resize_pic("http://c1.kgimg.com/custom/150/20230313/b.jpg", 600),
            "https://c1.kgimg.com/custom/600/20230313/b.jpg"
        );
        assert_eq!(
            resize_pic("http://imge.kugou.com/soft/collection/240/20200813/c.jpg", 500),
            "https://imge.kugou.com/soft/collection/500/20200813/c.jpg"
        );
        assert_eq!(resize_pic("https://example.com/150/20200813/x.jpg", 600), "https://example.com/150/20200813/x.jpg");
    }

    #[test]
    fn keeps_json_key_order() {
        let text = r#"{"data":{"tagids":{"主题":{"id":1},"语种":{"id":2},"风格":{"id":8}},"x":1}}"#;
        assert_eq!(ordered_keys(text, &["data", "tagids"]), ["主题", "语种", "风格"]);
    }

    #[test]
    fn signs_like_lx() {
        // md5(key + "a=1b=2" + key)
        assert_eq!(signature(&[("b", "2"), ("a", "1")], "k"), md5_hex("ka=1b=2k"));
    }
}

// ---------------------------------------------------------------- album / artist detail

const KMR_UA: &str = "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi";
const KMR_SEED: &str = "OIlwieks28dk2k092lksi2UIkp";

/// `openapi.kugou.com` signature: md5(seed + sorted `k=v` + raw body + seed).
fn kmr_sign(params: &[(&str, &str)], body: &str) -> String {
    let mut pairs: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    md5_hex(format!("{KMR_SEED}{}{body}{KMR_SEED}", pairs.concat()))
}

fn kmr_query(params: &[(&str, &str)]) -> String {
    params.iter().map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect::<Vec<_>>().join("&")
}

/// One `gateway.kugou.com` call: `router` selects the `x-router` backend, `tid` is `kg-tid`,
/// and `body` (JSON POST) is part of the signature, so it must be serialised once here.
async fn kmr(
    path: &str,
    router: Option<&str>,
    tid: &str,
    query: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<Value> {
    let time = (now_ms() / 1000).to_string();
    let mut params: Vec<(&str, &str)> = vec![
        ("appid", "1005"),
        ("clientver", "20489"),
        ("clienttime", &time),
        ("mid", "0"),
        ("dfid", "-"),
        ("uuid", "-"),
    ];
    params.extend_from_slice(query);
    let body_str = body.map(|b| b.to_string()).unwrap_or_default();
    let sig = kmr_sign(&params, &body_str);
    let url = format!("https://gateway.kugou.com{path}?{}&signature={sig}", kmr_query(&params));
    let mut hdrs: Vec<(&str, &str)> = vec![
        ("User-Agent", KMR_UA),
        ("mid", "0"),
        ("dfid", "-"),
        ("clienttime", &time),
        ("kg-rc", "1"),
        ("kg-tid", tid),
    ];
    if let Some(r) = router {
        hdrs.push(("x-router", r));
    }
    let resp = match body {
        Some(b) => post_json(&url, b, &hdrs).await,
        None => get_json(&url, &hdrs).await,
    }
    .with_context(|| format!("kg kmr {path}"))?;
    if resp.get("status").and_then(Value::as_i64) != Some(1) {
        bail!("kg kmr {path}: error_code {}", resp["error_code"]);
    }
    Ok(resp)
}

fn kmr_song(row: &Value, base: &Value, extra_duration: &Value) -> Option<MusicInfo> {
    let id = {
        let a = base.s("album_audio_id");
        if a.is_empty() { base.s("audio_id") } else { a }
    };
    if id.is_empty() || id == "0" {
        return None;
    }
    let audio = &row["audio_info"];
    let mut secs = row.u("timelen");
    if secs == 0 {
        secs = audio.u("duration") / 1000;
    }
    if secs == 0 {
        secs = extra_duration.u("duration") / 1000;
    }
    let pic = cover(&row["album_info"].s("cover")).or_else(|| cover(&row["extra"].s("cover")));
    let album_id = base.s("album_id");
    Some(song(
        RawSong {
            song_id: id.clone(),
            hash: audio.s("hash"),
            name: base.s("audio_name"),
            singer: base.s("author_name"),
            album: row["album_info"].s("album_name"),
            album_id: album_id.clone(),
            album_audio_id: id,
            secs,
            pic,
        },
        Vec::new(),
    ))
}

/// Album detail by real `album_id`: `/kmr/v2/albums` for the header, `/v1/album_audio/lite` for songs.
pub async fn album_detail(id: &str, page: u32) -> Result<SongListDetail> {
    let page = page.max(1);
    let ids = json!([{ "album_id": id }]);
    let info_body = json!({
        "data": ids,
        "is_buy": 0,
        "fields": "album_id,album_name,publish_date,sizable_cover,intro,author_name,authors,song_count",
    });
    let info = kmr("/kmr/v2/albums", Some("openapi.kugou.com"), "255", &[], Some(&info_body)).await?;
    let row = info["data"].as_array().and_then(|a| a.first()).cloned().unwrap_or(Value::Null);
    let (name, author, description, picture) = (
        row.s("album_name"),
        row.s("author_name"),
        row.s("intro"),
        cover(&row.s("sizable_cover")).unwrap_or_default(),
    );
    let info_count = row.u("song_count");

    let songs_body = json!({ "album_id": id, "is_buy": 0, "page": page, "pagesize": 30 });
    let resp = kmr(
        "/v1/album_audio/lite",
        Some("openapi.kugou.com"),
        "255",
        &[],
        Some(&songs_body),
    )
    .await?;
    let data = &resp["data"];
    let list: Vec<MusicInfo> = data["songs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| kmr_song(r, &r["base"], &r["audio_info"]))
        .collect();
    let total = data.u("total").max(info_count).max(list.len() as u64);
    Ok(SongListDetail {
        page,
        limit: list.len() as u32 + 1,
        total,
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name,
            img: picture,
            desc: Some(description).filter(|d| !d.is_empty()),
            author,
            play_count: String::new(),
        },
    })
}

/// Artist songs by real `author_id`, 100 per page.
pub async fn artist_detail(id: &str, page: u32) -> Result<SongListDetail> {
    let page = page.max(1);
    let info_body = json!({ "author_id": id });
    let info = kmr("/kmr/v3/author", Some("openapi.kugou.com"), "36", &[], Some(&info_body)).await?;
    let a = &info["data"];
    let (name, avatar, description, count) = (
        a.s("author_name"),
        a.s("sizable_avatar"),
        a.s("long_intro"),
        a.u("song_count"),
    );
    let (page_s, size_s) = (page.to_string(), "100");
    let resp = kmr(
        "/openapi/kmr/v2/audio_group/author",
        None,
        "36",
        &[
            ("author_id", id),
            ("area_code", "all"),
            ("sort", "1"),
            ("page", &page_s),
            ("pagesize", size_s),
            ("replace_api_version", "1"),
        ],
        None,
    )
    .await?;
    let data = &resp["data"];
    let list: Vec<MusicInfo> = data["songs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| kmr_song(r, r, &Value::Null))
        .collect();
    let total = data.u("total").max(count).max(list.len() as u64);
    Ok(SongListDetail {
        page,
        limit: list.len() as u32 + 1,
        total,
        list,
        source: SOURCE.into(),
        info: SongListInfo {
            name,
            img: cover(&avatar).unwrap_or_default(),
            desc: Some(description).filter(|d| !d.is_empty()),
            author: "热门歌曲".into(),
            play_count: String::new(),
        },
    })
}
