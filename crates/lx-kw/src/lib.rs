//! 酷我 Kuwo adapter. Ported from LX Music `src/renderer/utils/musicSdk/kw` (Apache-2.0).
//!
//! Every platform crate exposes exactly these functions; `lx-service` dispatches to them.

mod lyric;

use aes::Aes128;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ecb::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyInit};
use lx_core::http::{client, get_bytes, get_json, get_text, parse_json_loose, ValueExt};
use lx_core::regex::Regex;
use lx_core::urlencoding::{decode as url_decode, encode as url_encode};
use lx_core::util::{decode_name, format_play_count, format_play_time, md5_hex, now_ms};
use lx_core::*;
use lx_core::{serde_json, tokio};
use once_cell::sync::Lazy;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::time::Duration;


pub const SOURCE: &str = "kw";

const SEARCH_LIMIT: u32 = 30;
const BOARD_LIMIT: u32 = 100;
const SONGLIST_LIMIT: u32 = 36;
const SONG_LIMIT: u32 = 1000;
const RETRIES: usize = 3;

fn re(s: &str) -> Regex {
    Regex::new(s).expect("static regex")
}

static MINFO: Lazy<Regex> = Lazy::new(|| re(r"level:(\w+),bitrate:(\d+),format:(\w+),size:([\w.]+)"));
static LIST_LINK: Lazy<Regex> = Lazy::new(|| re(r"^.+/playlist(?:_detail)?/(\d+)(?:\?.*|&.*$|#.*$|$)"));
static PIC_HOST: Lazy<Regex> =
    Lazy::new(|| re(r"^https?://(?:img\d?\.kwcdn\.kuwo\.cn(?::\d+)?|img\d?\.sycdn\.kuwo\.cn|img\d?\.kuwo\.cn)/star/"));
static PIC_DIR_SIZE: Lazy<Regex> = Lazy::new(|| re(r"/star/(albumcover|starheads)/\d+/"));
static PIC_SUFFIX_SIZE: Lazy<Regex> = Lazy::new(|| re(r"(/star/userpl2015/.+_)\d+(\.\w+)$"));

/// Runs `f` up to [`RETRIES`] times (LX retries most kw calls), returning the last error.
async fn retry<T, F, Fut>(mut f: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut last = anyhow!("kw: no attempt");
    for _ in 0..RETRIES {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

// ---------- shared song helpers ----------

/// `formatSinger(decodeName(s))`.
fn singer(s: &str) -> String {
    decode_name(s).replace('&', "、")
}

/// Seconds -> "mm:ss"; LX shows `--/--` for 0, we leave it empty.
fn interval(secs: u64) -> Option<String> {
    (secs > 0).then(|| format_play_time(secs))
}

fn quality_rank(bitrate: &str) -> Option<(u8, &'static str)> {
    match bitrate {
        "128" => Some((1, "128k")),
        "320" => Some((2, "320k")),
        "2000" => Some((3, "flac")),
        "4000" => Some((4, "flac24bit")),
        // 酷我把这些高音质档就写在同一条 N_MINFO 里（带 size），不用额外请求，
        // 所以有就解析出来、没有也不影响原来的四档。
        "20201" => Some((5, "atmos")),
        "20501" => Some((6, "atmos_plus")),
        "20900" => Some((7, "master")),
        _ => None,
    }
}

/// Adds qualities from `(bitrate, size)` pairs, deduplicated and sorted low -> high like LX.
fn push_qualities<'a>(info: &mut MusicInfo, pairs: impl IntoIterator<Item = (&'a str, &'a str)>) {
    let mut found: Vec<(u8, &str, String)> = vec![];
    for (bitrate, size) in pairs {
        if let Some((rank, ty)) = quality_rank(bitrate) {
            if !found.iter().any(|f| f.0 == rank) {
                found.push((rank, ty, size.to_uppercase()));
            }
        }
    }
    found.sort_by_key(|f| f.0);
    for (_, ty, size) in found {
        info.push_quality(ty, (!size.is_empty()).then_some(size), None);
    }
}

/// Parses `N_MINFO` strings such as `level:p,bitrate:320,format:mp3,size:11.42Mb;...`.
fn push_minfo(info: &mut MusicInfo, minfo: &str) {
    let caps: Vec<_> = minfo.split(';').filter_map(|p| MINFO.captures(p)).collect();
    push_qualities(info, caps.iter().map(|c| (c.get(2).map_or("", |m| m.as_str()), c.get(4).map_or("", |m| m.as_str()))));
}

struct Song<'a> {
    id: String,
    name: &'a str,
    artist: &'a str,
    album: &'a str,
    album_id: String,
    secs: u64,
    pic: Option<String>,
}

fn build(s: Song) -> MusicInfo {
    let mut m = MusicInfo::online(SOURCE, s.id, decode_name(s.name), singer(s.artist));
    m.interval = interval(s.secs);
    m.meta.album_name = decode_name(s.album);
    m.meta.album_id = (!s.album_id.is_empty()).then_some(s.album_id);
    m.meta.pic_url = s.pic.filter(|p| p.starts_with("http"));
    m
}

/// `web_albumpic_short` (`120/s4s11/89/774616642.jpg`) -> a 500 px album cover URL.
fn album_pic_short(short: &str) -> Option<String> {
    let rest = short.split_once('/')?.1;
    (!rest.is_empty()).then(|| format!("https://img1.kuwo.cn/star/albumcover/500/{rest}"))
}

/// Points `http://imgN.kwcdn.kuwo.cn/star/...` (whose TLS cert does not match) and other
/// plain-http kuwo image hosts at `https://img1.kuwo.cn`, which serves the same paths.
fn https_pic(url: &str) -> String {
    PIC_HOST.replace(url, "https://img1.kuwo.cn/star/").into_owned()
}

fn opt_pic(url: &str) -> Option<String> {
    url.starts_with("http").then(|| https_pic(url))
}

// ---------- search ----------

/// Song search. `page` starts at 1.
pub async fn search(keyword: &str, page: u32, limit: u32) -> Result<SearchResult> {
    let limit = if limit == 0 { SEARCH_LIMIT } else { limit };
    let url = format!(
        "http://search.kuwo.cn/r.s?client=kt&all={}&pn={}&rn={limit}&uid=794762570&ver=kwplayer_ar_9.2.2.1&vipver=1\
         &show_copyright_off=1&newver=1&ft=music&cluster=0&strategy=2012&encoding=utf8&rformat=json&vermerge=1&mobi=1&issubtitle=1",
        url_encode(keyword),
        page.max(1) - 1,
    );
    let body = retry(|| async {
        let body = get_json(&url, &[]).await?;
        if body.s("TOTAL") != "0" && body.s("SHOW") == "0" {
            bail!("kw search: empty page, retrying");
        }
        Ok(body)
    })
    .await
    .context("kw search")?;
    let list: Vec<MusicInfo> = body["abslist"]
        .as_array()
        .map(|a| a.iter().map(search_item).collect())
        .unwrap_or_default();
    let total = body.u("TOTAL");
    Ok(SearchResult { list, all_page: total.div_ceil(limit as u64) as u32, total, limit, source: SOURCE.into() })
}

/// Catalogue search — artists / albums / playlists. Kuwo's public `r.s`
/// endpoint is unsigned (`ft=artist|album|playlist`) and `pn` is 0-based.
pub async fn search_catalog(keyword: &str, kind: &str, page: u32, limit: u32) -> Result<CatalogResult> {
    let ft = match kind {
        "artist" => "artist",
        "album" => "album",
        "playlist" => "playlist",
        other => bail!("kw catalogue: unknown kind `{other}`"),
    };
    let page = page.max(1);
    let limit = limit.clamp(1, 100);
    let url = format!(
        "http://search.kuwo.cn/r.s?client=kt&all={}&pn={}&rn={limit}&ft={ft}&encoding=utf8&rformat=json&mobi=1",
        url_encode(keyword),
        page - 1,
    );
    let body = get_json(&url, &[("User-Agent", "Mozilla/5.0")]).await.context("kw catalogue")?;
    let rows = if ft == "album" { &body["albumlist"] } else { &body["abslist"] };
    let mut list = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let (id, name, creator, cover, count) = match ft {
            "artist" => (
                row.s("ARTISTID"),
                row.s("ARTIST"),
                String::new(),
                kuwo_cover(&row.s("BASEPICPATH"), &row.s("PICPATH")),
                row.u("SONGNUM"),
            ),
            "album" => (
                row.s("albumid"),
                row.s("name"),
                row.s("artist"),
                opt_pic(&row.s("img")).unwrap_or_default(),
                row.u("musiccnt"),
            ),
            _ => (
                row.s("playlistid"),
                row.s("name"),
                row.s("nickname"),
                {
                    let big = row.s("hts_pic");
                    if big.is_empty() { opt_pic(&row.s("pic")).unwrap_or_default() } else { opt_pic(&big).unwrap_or_default() }
                },
                row.u("songnum"),
            ),
        };
        if id.is_empty() || name.is_empty() {
            continue;
        }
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
    let total = body.u("TOTAL");
    Ok(CatalogResult { all_page: (total as f64 / limit as f64).ceil() as u32, list, total })
}

/// `PICPATH` is relative to `BASEPICPATH` (which is plain http).
fn kuwo_cover(base: &str, path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let joined = if path.starts_with("http") {
        path.to_string()
    } else if base.is_empty() {
        format!("http://img1.kuwo.cn/star/starheads/{path}")
    } else {
        format!("{base}{path}")
    };
    opt_pic(&joined).unwrap_or(joined)
}

fn search_item(v: &Value) -> MusicInfo {
    let mut m = build(Song {
        id: v.s("MUSICRID").trim_start_matches("MUSIC_").to_string(),
        name: v["SONGNAME"].as_str().unwrap_or_default(),
        artist: v["ARTIST"].as_str().unwrap_or_default(),
        album: v["ALBUM"].as_str().unwrap_or_default(),
        album_id: decode_name(&v.s("ALBUMID")),
        secs: v.u("DURATION"),
        pic: album_pic_short(&v.s("web_albumpic_short")),
    });
    push_minfo(&mut m, &v.s("N_MINFO"));
    m
}

/// Search box suggestions.
pub async fn tip_search(keyword: &str) -> Result<Vec<String>> {
    let url = format!(
        "https://tips.kuwo.cn/t.s?corp=kuwo&newver=3&p2p=1&notrace=0&c=mbox&w={}&encoding=utf8&rformat=json",
        url_encode(keyword)
    );
    let body = get_json(&url, &[("Referer", "http://www.kuwo.cn/")]).await.context("kw tip search")?;
    let items = body["WORDITEMS"].as_array().context("kw tip search: no WORDITEMS")?;
    Ok(items.iter().map(|i| i.s("RELWORD")).filter(|s| !s.is_empty()).collect())
}

/// Hot search keywords.
pub async fn hot_search() -> Result<Vec<String>> {
    const URL: &str = "http://hotword.kuwo.cn/hotword.s?prod=kwplayer_ar_9.3.0.1&corp=kuwo&newver=2&vipver=9.3.0.1\
        &source=kwplayer_ar_9.3.0.1_40.apk&p2p=1&notrace=0&uid=0&plat=kwplayer_ar&rformat=json&encoding=utf8&tabid=1";
    let body = retry(|| async {
        let body = get_json(URL, &[("User-Agent", "Dalvik/2.1.0 (Linux; U; Android 9;)")]).await?;
        if body.s("status") != "ok" {
            bail!("kw hot search: status {}", body.s("status"));
        }
        Ok(body)
    })
    .await?;
    let list = body["tagvalue"].as_array().context("kw hot search: no tagvalue")?;
    Ok(list.iter().map(|i| i.s("key")).filter(|s| !s.is_empty()).collect())
}

// ---------- lyric / pic ----------

/// 酷我网页接口只给歌手 / 专辑 / 时长，没有曲目号、发行日期、流派、公司这些字段，
/// 所以这里没有可补的元数据（加密的 mobi 接口不在本项目的调用范围内）。
pub async fn meta(_info: &MusicInfo) -> Result<Option<MusicMeta>> {
    Ok(None)
}

/// Lyrics for a song from this platform. `lxlyric` is per-word when kuwo has it.
pub async fn lyric(info: &MusicInfo) -> Result<LyricInfo> {
    let url = format!(
        "http://mlyric.kuwo.cn/mobi.s?f=web&type=lyric&lrcx=1&rid={}&encode=utf8",
        url_encode(&info.meta.song_id)
    );
    let raw = get_bytes(&url, &[]).await.context("kw lyric")?;
    lyric::parse(&lyric::decode_lyric(&raw)?)
}

/// Cover URL when `info.meta.pic_url` is empty (500 px album cover).
pub async fn pic(info: &MusicInfo) -> Result<Option<String>> {
    if let Some(p) = info.meta.pic_url.as_ref().filter(|p| !p.is_empty()) {
        return Ok(Some(p.clone()));
    }
    let url = format!(
        "http://artistpicserver.kuwo.cn/pic.web?corp=kuwo&type=rid_pic&pictype=500&size=500&rid={}",
        url_encode(&info.meta.song_id)
    );
    let body = get_text(&url, &[]).await.context("kw pic")?;
    Ok(opt_pic(body.trim()))
}

// ---------- leaderboards ----------

const BOARDS: &[(&str, &str)] = &[
    ("93", "飙升榜"), ("17", "新歌榜"), ("16", "热歌榜"), ("158", "抖音热歌榜"), ("292", "铃声榜"),
    ("284", "热评榜"), ("290", "ACG新歌榜"), ("286", "台湾KKBOX榜"), ("279", "冬日暖心榜"),
    ("281", "巴士随身听榜"), ("255", "KTV点唱榜"), ("280", "家务进行曲榜"), ("282", "熬夜修仙榜"),
    ("283", "枕边轻音乐榜"), ("278", "古风音乐榜"), ("264", "Vlog音乐榜"), ("242", "电音榜"),
    ("187", "流行趋势榜"), ("204", "现场音乐榜"), ("186", "ACG神曲榜"), ("185", "最强翻唱榜"),
    ("26", "经典怀旧榜"), ("104", "华语榜"), ("182", "粤语榜"), ("22", "欧美榜"), ("184", "韩语榜"),
    ("183", "日语榜"), ("145", "会员畅听榜"), ("153", "网红新歌榜"), ("64", "影视金曲榜"),
    ("176", "DJ嗨歌榜"), ("106", "真声音"), ("12", "Billboard榜"), ("49", "iTunes音乐榜"),
    ("180", "beatport电音榜"), ("13", "英国UK榜"), ("164", "百大DJ榜"), ("246", "YouTube音乐排行榜"),
    ("265", "韩国Genie榜"), ("14", "韩国M-net榜"), ("8", "香港电台榜"), ("15", "日本公信榜"),
    ("151", "腾讯音乐人原创榜"),
];

/// Board icons from kuwo's chart tree: one request, best effort, short timeout.
async fn board_pics() -> HashMap<String, String> {
    let fetch = async {
        let text = client()
            .get("http://qukudata.kuwo.cn/q.k?op=query&cont=tree&node=2&pn=0&rn=1000&fmt=json&level=2")
            .timeout(Duration::from_secs(4))
            .send()
            .await?
            .text()
            .await?;
        parse_json_loose(&text)
    };
    let Ok(body) = fetch.await else { return HashMap::new() };
    body["child"]
        .as_array()
        .map(|c| {
            c.iter()
                .filter(|b| b.s("source") == "1")
                .filter_map(|b| Some((b.s("sourceid"), opt_pic(&b.s("pic"))?)))
                .collect()
        })
        .unwrap_or_default()
}

/// All charts of this platform (LX's fixed list; icons when kuwo's chart tree answers).
pub async fn leaderboards() -> Result<Vec<BoardItem>> {
    let pics = board_pics().await;
    Ok(BOARDS
        .iter()
        .map(|(id, name)| BoardItem {
            id: format!("kw__{id}"),
            name: name.to_string(),
            bangid: id.to_string(),
            pic: pics.get(*id).cloned(),
        })
        .collect())
}

/// `wbdCrypto`: AES-128-ECB + MD5 signature used by `wbd.kuwo.cn`.
mod wbd {
    use super::*;

    const KEY: [u8; 16] = [112, 87, 39, 61, 199, 250, 41, 191, 57, 68, 45, 114, 221, 94, 140, 228];
    const APP_ID: &str = "y67sprxhhpws";

    pub fn build_param(json: &str) -> String {
        let enc = ecb::Encryptor::<Aes128>::new(&KEY.into()).encrypt_padded_vec_mut::<Pkcs7>(json.as_bytes());
        let data = B64.encode(enc);
        let time = now_ms();
        let sign = md5_hex(format!("{APP_ID}{data}{time}")).to_uppercase();
        format!("data={}&time={time}&appId={APP_ID}&sign={sign}", url_encode(&data))
    }

    pub fn decode(body: &str) -> Result<Value> {
        let b64 = url_decode(body.trim()).context("kw wbd: url decode")?;
        let raw = B64.decode(b64.as_bytes()).context("kw wbd: base64")?;
        let plain = ecb::Decryptor::<Aes128>::new(&KEY.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&raw)
            .map_err(|e| anyhow!("kw wbd: decrypt: {e}"))?;
        Ok(serde_json::from_slice(&plain)?)
    }
}

/// Songs of one chart. `page` starts at 1; 100 songs per page.
pub async fn leaderboard_list(bangid: &str, page: u32) -> Result<BoardListResult> {
    let page = page.max(1);
    let data = retry(|| async {
        let req = format!(
            r#"{{"uid":"","devId":"","sFrom":"kuwo_sdk","user_type":"AP","carSource":"kwplayercar_ar_6.0.1.0_apk_keluze.apk","id":{},"pn":{},"rn":{BOARD_LIMIT}}}"#,
            serde_json::to_string(bangid)?,
            page - 1
        );
        let url = format!("https://wbd.kuwo.cn/api/bd/bang/bang_info?{}", wbd::build_param(&req));
        let body = wbd::decode(&get_text(&url, &[]).await?)?;
        if body.u("code") != 200 || !body["data"]["musiclist"].is_array() {
            bail!("kw board {bangid}: code {}", body.s("code"));
        }
        Ok(body["data"].clone())
    })
    .await?;
    let list = data["musiclist"].as_array().map(|a| a.iter().map(board_item).collect()).unwrap_or_default();
    Ok(BoardListResult { list, total: data.u("total"), limit: BOARD_LIMIT, page, source: SOURCE.into() })
}

fn board_item(v: &Value) -> MusicInfo {
    let mut m = build(Song {
        id: v.s("id"),
        name: v["name"].as_str().unwrap_or_default(),
        artist: v["artist"].as_str().unwrap_or_default(),
        album: v["album"].as_str().unwrap_or_default(),
        album_id: v.s("albumId"),
        secs: v.u("duration"),
        pic: opt_pic(&v.s("pic")),
    });
    push_minfo(&mut m, &v.s("n_minfo"));
    m
}

// ---------- playlist square ----------

/// Sort options of the playlist square.
pub fn songlist_sorts() -> Vec<SongListSort> {
    [("new", "最新"), ("hot", "最热")]
        .into_iter()
        .map(|(id, name)| SongListSort { id: id.into(), name: name.into() })
        .collect()
}

async fn wapi(url: &str) -> Result<Value> {
    retry(|| async {
        let body = get_json(url, &[]).await?;
        if body.u("code") != 200 {
            bail!("kw: code {} from {url}", body.s("code"));
        }
        Ok(body)
    })
    .await
}

fn tag_of(v: &Value) -> Tag {
    Tag { id: format!("{}-{}", v.s("id"), v.s("digest")), name: v.s("name") }
}

/// Tag groups of the playlist square. Tag ids are `{id}-{digest}`.
pub async fn songlist_tags() -> Result<TagsResult> {
    let (tags, hot) = tokio::try_join!(
        wapi("http://wapi.kuwo.cn/api/pc/classify/playlist/getTagList?cmd=rcm_keyword_playlist&user=0&prod=kwplayer_pc_9.0.5.0\
              &vipver=9.0.5.0&source=kwplayer_pc_9.0.5.0&loginUid=0&loginSid=0&appUid=76039576"),
        wapi("http://wapi.kuwo.cn/api/pc/classify/playlist/getRcmTagList?loginUid=0&loginSid=0&appUid=76039576"),
    )
    .context("kw songlist tags")?;
    let empty = vec![];
    let tags = tags["data"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .map(|g| TagGroup {
            name: g.s("name"),
            list: g["data"].as_array().unwrap_or(&empty).iter().map(tag_of).collect(),
        })
        .collect();
    let hot_tag = hot["data"][0]["data"].as_array().unwrap_or(&empty).iter().map(tag_of).collect();
    Ok(TagsResult { hot_tag, tags, source: SOURCE.into() })
}

fn playlist_card(v: &Value, with_count: bool) -> SongListItem {
    let count = v.u("listencnt");
    SongListItem {
        id: format!("digest-{}__{}", v.s("digest"), v.s("id")),
        name: decode_name(&v.s("name")),
        img: opt_pic(&v.s("img")).unwrap_or_default(),
        author: decode_name(&v.s("uname")),
        play_count: if with_count && v.get("listencnt").is_some() { format_play_count(count) } else { String::new() },
        desc: Some(decode_name(&v.s("desc"))).filter(|d| !d.is_empty()),
        total: Some(v.u("total")).filter(|&t| t > 0),
        time: None,
        source: SOURCE.into(),
    }
}

/// Playlist cards. Empty `tag_id` means all (sorted by `sort_id`); tagged lists ignore the sort.
/// `page` starts at 1. Ids look like `digest-8__3678442295` (8 playlist, 13 album, 5 list node).
pub async fn songlist_list(sort_id: &str, tag_id: &str, page: u32) -> Result<SongListPage> {
    let page = page.max(1);
    let (id, ty) = tag_id.split_once('-').unwrap_or((tag_id, ""));
    if !tag_id.is_empty() && ty == "43" {
        // 专区 (zones): one fixed page of mixed playlists / albums.
        let url = format!("http://mobileinterfaces.kuwo.cn/er.s?type=get_pc_qz_data&f=web&id={}&prod=pc", url_encode(id));
        let body = retry(|| async {
            let body = get_json(&url, &[]).await?;
            if body.as_array().is_none_or(|a| a.is_empty()) {
                bail!("kw zone {id}: empty");
            }
            Ok(body)
        })
        .await?;
        let mut seen = HashSet::new();
        let list: Vec<SongListItem> = body
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|g| g["list"].as_array().cloned().unwrap_or_default())
            .filter(|i| matches!(i["type"].as_str(), Some("songlist" | "list" | "album")))
            .map(|i| playlist_card(&i, false))
            .filter(|c| seen.insert(c.id.clone()))
            .collect();
        let n = list.len() as u32;
        return Ok(SongListPage { list, total: n as u64, page, limit: n.max(1), source: SOURCE.into() });
    }
    let url = if tag_id.is_empty() {
        format!(
            "http://wapi.kuwo.cn/api/pc/classify/playlist/getRcmPlayList?loginUid=0&loginSid=0&appUid=76039576&pn={page}&rn={SONGLIST_LIMIT}&order={}",
            url_encode(sort_id)
        )
    } else if ty == "10000" {
        format!(
            "http://wapi.kuwo.cn/api/pc/classify/playlist/getTagPlayList?loginUid=0&loginSid=0&appUid=76039576&pn={page}&id={}&rn={SONGLIST_LIMIT}",
            url_encode(id)
        )
    } else {
        bail!("kw songlist: unsupported tag id {tag_id}");
    };
    let body = wapi(&url).await.context("kw songlist list")?;
    let data = &body["data"];
    let list = data["data"].as_array().map(|a| a.iter().map(|i| playlist_card(i, true)).collect()).unwrap_or_default();
    let limit = match data.u("rn") as u32 {
        0 => SONGLIST_LIMIT,
        n => n,
    };
    Ok(SongListPage { list, total: data.u("total"), page, limit, source: SOURCE.into() })
}

// ---------- playlist detail ----------

/// Playlist detail with its songs (up to 1000 per page; Bodian links 300).
///
/// `id` is a `SongListItem.id` (`digest-8__…`, `digest-13__…` album, `digest-5__…`), a bare
/// playlist id, a `kuwo.cn/playlist_detail/<id>` link, or a Bodian `…/bodian/…playlistId=…` link.
pub async fn songlist_detail(id: &str, page: u32) -> Result<SongListDetail> {
    let page = page.max(1);
    let id = id.trim();
    if id.contains("/bodian/") {
        return bodian_detail(id, page).await;
    }
    if id.contains(['?', '&', ':', '/']) {
        let pid = LIST_LINK.replace(id, "$1");
        return playlist_detail(&pid, page, true).await;
    }
    if let Some(rest) = id.strip_prefix("digest-") {
        let (digest, pid) = rest.split_once("__").context("kw songlist: bad id")?;
        return match digest {
            "8" => playlist_detail(pid, page, true).await,
            "13" => album_detail(pid, page).await,
            _ => {
                let url = format!(
                    "http://qukudata.kuwo.cn/q.k?op=query&cont=ninfo&node={}&pn=0&rn=1&fmt=json&src=mbox&level=2",
                    url_encode(pid)
                );
                let node = retry(|| async {
                    let body = get_json(&url, &[]).await?;
                    let child = body["child"].as_array().context("kw list node: no child")?;
                    child.first().map(|c| c.s("sourceid")).context("kw list node: empty")
                })
                .await?;
                playlist_detail(&node, page, false).await
            }
        };
    }
    playlist_detail(id, page, true).await
}

async fn playlist_detail(pid: &str, page: u32, pl2012: bool) -> Result<SongListDetail> {
    let extra = if pl2012 { "&encode=utf8&vipver=MUSIC_9.0.5.0_W1&newver=1" } else { "&encode=utf-8" };
    let url = format!(
        "http://nplserver.kuwo.cn/pl.svc?op=getlistinfo&pid={}&pn={}&rn={SONG_LIMIT}&keyset=pl2012&identity=kuwo&pcmp4=1{extra}",
        url_encode(pid),
        page - 1
    );
    let body = retry(|| async {
        let body = get_json(&url, &[]).await?;
        if body.s("result") != "ok" {
            bail!("kw playlist {pid}: result {}", body.s("result"));
        }
        Ok(body)
    })
    .await?;
    let list = body["musiclist"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| {
                    let mut m = build(Song {
                        id: v.s("id"),
                        name: v["name"].as_str().unwrap_or_default(),
                        artist: v["artist"].as_str().unwrap_or_default(),
                        album: v["album"].as_str().unwrap_or_default(),
                        album_id: v.s("albumid"),
                        secs: v.u("duration"),
                        pic: opt_pic(&v.s("albumpic")).map(|p| resize_pic(&p, 500)),
                    });
                    push_minfo(&mut m, &v.s("N_MINFO"));
                    m
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(SongListDetail {
        list,
        page,
        limit: match body.u("rn") as u32 {
            0 => SONG_LIMIT,
            n => n,
        },
        total: body.u("total"),
        source: SOURCE.into(),
        info: SongListInfo {
            name: decode_name(&body.s("title")),
            img: opt_pic(&body.s("pic")).map(|p| resize_pic(&p, 500)).unwrap_or_default(),
            desc: Some(decode_name(&body.s("info"))).filter(|d| !d.is_empty()),
            author: decode_name(&body.s("uname")),
            play_count: format_play_count(body.u("playnum")),
        },
    })
}

/// LX `objStr2JSON`: kuwo's `{'a':'b'}` single-quoted objects -> JSON. A quote closes a
/// string only when the next non-space char is `, : } ]`, so `Don't` survives.
fn obj_str_to_json(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if !in_str {
            if c == '\'' {
                in_str = true;
                out.push('"');
            } else {
                out.push(c);
            }
        } else {
            match c {
                '\\' if chars.get(i + 1) == Some(&'\'') => {
                    out.push('\'');
                    i += 1;
                }
                '\\' => {
                    out.push('\\');
                    if let Some(n) = chars.get(i + 1) {
                        out.push(*n);
                        i += 1;
                    }
                }
                '\'' => {
                    let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
                    if matches!(next, None | Some(',' | ':' | '}' | ']')) {
                        in_str = false;
                        out.push('"');
                    } else {
                        out.push('\'');
                    }
                }
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => {}
                c => out.push(c),
            }
        }
        i += 1;
    }
    out
}

pub async fn album_detail(album_id: &str, page: u32) -> Result<SongListDetail> {
    let url = format!(
        "http://search.kuwo.cn/r.s?pn={}&rn={SONG_LIMIT}&stype=albuminfo&albumid={}&show_copyright_off=0&encoding=utf&vipver=MUSIC_9.1.0",
        page - 1,
        url_encode(album_id)
    );
    let body = retry(|| async {
        let text = get_text(&url, &[]).await?;
        let body: Value = serde_json::from_str(&obj_str_to_json(text.trim())).context("kw album: parse")?;
        if !body["musiclist"].is_array() {
            bail!("kw album {album_id}: no musiclist");
        }
        Ok(body)
    })
    .await?;
    let album_name = decode_name(&body.s("name"));
    let cover = [body.s("img"), body.s("hts_img")]
        .iter()
        .find_map(|p| opt_pic(p))
        .map(|p| resize_pic(&p, 500));
    let list = body["musiclist"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| {
                    let mut m = build(Song {
                        id: v.s("id"),
                        name: v["name"].as_str().unwrap_or_default(),
                        artist: v["artist"].as_str().unwrap_or_default(),
                        album: &album_name,
                        album_id: body.s("albumid"),
                        secs: v.u("duration"),
                        pic: album_pic_short(&v.s("web_albumpic_short")).or_else(|| cover.clone()),
                    });
                    let minfo = v.s("N_MINFO");
                    if MINFO.is_match(&minfo) {
                        push_minfo(&mut m, &minfo);
                    } else {
                        // LX's album path: formats only, no sizes.
                        let formats = v.s("formats");
                        let has = |f: &str| formats.split('|').any(|x| x == f);
                        let pairs = [("128", "MP3128"), ("320", "MP3H"), ("2000", "ALFLAC"), ("4000", "HIRFLAC")];
                        push_qualities(&mut m, pairs.into_iter().filter(|(_, f)| has(f)).map(|(b, _)| (b, "")));
                    }
                    m
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(SongListDetail {
        list,
        page,
        limit: SONG_LIMIT,
        total: body.u("songnum"),
        source: SOURCE.into(),
        info: SongListInfo {
            name: album_name,
            img: cover.unwrap_or_default(),
            desc: Some(decode_name(&body.s("info"))).filter(|d| !d.is_empty()),
            author: decode_name(&body.s("artist")),
            play_count: String::new(),
        },
    })
}

/// Artist songs by real `artistid` (`stype=artist2music`), 100 per page.
pub async fn artist_detail(artist_id: &str, page: u32) -> Result<SongListDetail> {
    let page = page.max(1);
    let url = format!(
        "http://search.kuwo.cn/r.s?pn={}&rn={SONG_LIMIT}&stype=artist2music&artistid={}&show_copyright_off=0&encoding=utf&vipver=MUSIC_9.1.0",
        page - 1,
        url_encode(artist_id)
    );
    let body = retry(|| async {
        let text = get_text(&url, &[]).await?;
        let body: Value = serde_json::from_str(&obj_str_to_json(text.trim())).context("kw artist: parse")?;
        if !body["musiclist"].is_array() {
            bail!("kw artist {artist_id}: no musiclist");
        }
        Ok(body)
    })
    .await?;
    let name = decode_name(&body.s("artist"));
    let total = body.u("total");
    let list = body["musiclist"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| {
                    let album_name = v.s("album");
                    let mut m = build(Song {
                        id: v.s("id"),
                        name: v["name"].as_str().unwrap_or_default(),
                        artist: v["artist"].as_str().unwrap_or_default(),
                        album: &album_name,
                        album_id: v.s("albumid"),
                        secs: v.u("duration"),
                        pic: opt_pic(&v.s("web_albumpic_short")),
                    });
                    let minfo = v.s("N_MINFO");
                    if MINFO.is_match(&minfo) {
                        push_minfo(&mut m, &minfo);
                    } else {
                        let formats = v.s("formats");
                        let has = |f: &str| formats.split('|').any(|x| x == f);
                        let pairs = [("128", "MP3128"), ("320", "MP3H"), ("2000", "ALFLAC"), ("4000", "HIRFLAC")];
                        push_qualities(&mut m, pairs.into_iter().filter(|(_, f)| has(f)).map(|(b, _)| (b, "")));
                    }
                    m
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(SongListDetail {
        list,
        page,
        limit: SONG_LIMIT,
        total,
        source: SOURCE.into(),
        info: SongListInfo {
            name,
            img: String::new(),
            desc: None,
            author: "热门歌曲".into(),
            play_count: String::new(),
        },
    })
}

fn req_id() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    md5_hex(format!("{}-{}", now_ms(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))
}

const BD_UA: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/86.0.4240.198 Safari/537.36";

async fn bodian_get(url: &str) -> Result<Value> {
    let body = get_json(url, &[("User-Agent", BD_UA), ("plat", "h5")]).await?;
    if body.u("code") != 200 {
        bail!("kw bodian: code {}", body.s("code"));
    }
    Ok(body)
}

/// Bodian (波点) share links: `…/bodian/collection.html?uid=…&playlistId=…&source=4|5`.
async fn bodian_detail(link: &str, page: u32) -> Result<SongListDetail> {
    let param = |k: &str| {
        Regex::new(&format!(r"{k}=(\d+)")).ok().and_then(|r| r.captures(link)).map(|c| c[1].to_string())
    };
    let list_id = param("playlistId").context("kw bodian: no playlistId")?;
    let source = param("source").unwrap_or_default();
    let list_url = format!(
        "https://bd-api.kuwo.cn/api/service/playlist/{list_id}/musicList?reqId={}&source={source}&pn={page}&rn={SONG_LIMIT}",
        req_id()
    );
    let info_fut = async {
        match source.as_str() {
            "4" => {
                let url = format!("https://bd-api.kuwo.cn/api/service/playlist/info/{list_id}?reqId={}&source={source}", req_id());
                let d = bodian_get(&url).await.ok()?["data"].clone();
                Some(SongListInfo {
                    name: d.s("name"),
                    img: d.s("pic"),
                    desc: Some(d.s("description")).filter(|s| !s.is_empty()),
                    author: d.s("creatorName"),
                    play_count: format_play_count(d.u("playNum")),
                })
            }
            "5" => {
                let uid = param("uid").unwrap_or_else(|| list_id.clone());
                let url = format!("https://bd-api.kuwo.cn/api/ucenter/users/pub/{uid}?reqId={}", req_id());
                let u = bodian_get(&url).await.ok()?["data"]["userInfo"].clone();
                let nick = u.s("nickname");
                Some(SongListInfo { name: format!("{nick}喜欢的音乐"), img: u.s("headImg"), desc: None, author: nick, play_count: String::new() })
            }
            _ => None,
        }
    };
    let (list, info) = tokio::join!(retry(|| bodian_get(&list_url)), info_fut);
    let list = list?;
    let data = &list["data"];
    let songs = data["list"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| {
                    let artists = v["artists"].as_array().map(|a| a.iter().map(|s| s.s("name")).collect::<Vec<_>>());
                    let mut m = build(Song {
                        id: v.s("id"),
                        name: v["name"].as_str().unwrap_or_default(),
                        artist: "",
                        album: v["album"].as_str().unwrap_or_default(),
                        album_id: v.s("albumId"),
                        secs: v.u("duration"),
                        pic: opt_pic(&v.s("albumPic")),
                    });
                    m.singer = artists.map(|a| a.join("、")).unwrap_or_else(|| singer(&v.s("artist")));
                    let audios: Vec<(String, String)> = v["audios"]
                        .as_array()
                        .map(|a| a.iter().map(|x| (x.s("bitrate"), x.s("size"))).collect())
                        .unwrap_or_default();
                    push_qualities(&mut m, audios.iter().map(|(b, s)| (b.as_str(), s.as_str())));
                    m
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(SongListDetail {
        list: songs,
        page,
        limit: data.u("pageSize") as u32,
        total: data.u("total"),
        source: SOURCE.into(),
        info: info.unwrap_or_default(),
    })
}

// ---------- cover sizing ----------

/// Rewrites a kuwo cover URL to about `px`×`px` and onto an https host.
///
/// `/star/albumcover/<n>/` and `/star/starheads/<n>/` take any size (the CDN scales on the fly);
/// playlist covers `/star/userpl2015/…_<n>.jpg` are capped at the uploaded size (often 600).
/// Sizes snap up to common values so the CDN cache is hit more often. Other URLs only get
/// the https host fix.
pub fn resize_pic(url: &str, px: u32) -> String {
    const SIZES: [u32; 7] = [120, 150, 240, 300, 500, 700, 1000];
    let size = SIZES.into_iter().find(|&s| s >= px).unwrap_or(1000);
    let url = https_pic(url);
    let url = PIC_DIR_SIZE.replace(&url, format!("/star/${{1}}/{size}/").as_str()).into_owned();
    PIC_SUFFIX_SIZE.replace(&url, format!("${{1}}{size}${{2}}").as_str()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize() {
        assert_eq!(
            resize_pic("http://img1.kwcdn.kuwo.cn:81/star/albumcover/120/s4s11/89/774616642.jpg", 600),
            "https://img1.kuwo.cn/star/albumcover/700/s4s11/89/774616642.jpg"
        );
        assert_eq!(
            resize_pic("http://img1.kuwo.cn/star/userpl2015/39/22/1767454381291_224568039_150.jpg", 300),
            "https://img1.kuwo.cn/star/userpl2015/39/22/1767454381291_224568039_300.jpg"
        );
        let other = "https://zimg.kuwo.cn/bang/5/5/1796112004143_489929.png";
        assert_eq!(resize_pic(other, 600), other);
    }

    #[test]
    fn obj_str() {
        let v: Value = serde_json::from_str(&obj_str_to_json(r#"{'a':'Don't "x"','b':[{'c':1}],'d':'e'}"#)).unwrap();
        assert_eq!(v["a"], "Don't \"x\"");
        assert_eq!(v["b"][0]["c"], 1);
    }

    #[test]
    fn minfo_order() {
        let mut m = MusicInfo::online(SOURCE, "1", "a", "b");
        push_minfo(&mut m, "level:h,bitrate:128,format:mp3,size:3.86Mb;level:hr,bitrate:4000,format:flac,size:48.38Mb;level:ff,bitrate:2000,format:flac,size:48.38Mb;level:p,bitrate:320,format:mp3,size:9.64Mb;level:zp,bitrate:20000,format:zp,size:zpMb");
        let tys: Vec<_> = m.meta.qualitys.iter().map(|q| q.ty.as_str()).collect();
        assert_eq!(tys, ["128k", "320k", "flac", "flac24bit"]);
        assert_eq!(m.meta.qualitys[0].size.as_deref(), Some("3.86MB"));
    }

    #[test]
    fn minfo_keeps_master_and_atmos() {
        // 同一条 N_MINFO 里带母带/全景声时也要解析出来，且排在无损之上
        let mut m = MusicInfo::online(SOURCE, "1", "a", "b");
        push_minfo(
            &mut m,
            "level:p,bitrate:320,format:mp3,size:9.64Mb;level:h,bitrate:128,format:mp3,size:3.86Mb;\
             level:ff,bitrate:2000,format:flac,size:48.38Mb;level:hr,bitrate:4000,format:flac,size:120.1Mb;\
             level:at,bitrate:20201,format:flac,size:130.2Mb;level:atp,bitrate:20501,format:flac,size:135.4Mb;\
             level:mv,bitrate:20900,format:flac,size:210.7Mb",
        );
        let tys: Vec<_> = m.meta.qualitys.iter().map(|q| q.ty.as_str()).collect();
        assert_eq!(tys, ["128k", "320k", "flac", "flac24bit", "atmos", "atmos_plus", "master"]);
        let master = m.meta.qualitys.last().unwrap();
        assert_eq!(master.size.as_deref(), Some("210.7MB"));
    }
}
