use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Accepts a JSON string or number and keeps it as a string.
pub fn de_string_or_number<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

fn de_opt_string_or_number<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = Option::<Value>::deserialize(d)?;
    Ok(match v {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(other) => Some(other.to_string()),
    })
}

/// One playable quality, e.g. `{"type": "320k", "size": "9.12M"}`.
/// `hash` is only used by Kugou (`kg`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QualityInfo {
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct QualityDetail {
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// LX v2 `meta`. Platform-only fields are optional and skipped when empty.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MusicMeta {
    /// Song id on the platform (mg: copyrightId, tx: songmid, kg: audio id / hash, kw: rid without `MUSIC_`).
    #[serde(deserialize_with = "de_string_or_number", default)]
    pub song_id: String,
    #[serde(default)]
    pub album_name: String,
    #[serde(default)]
    pub pic_url: Option<String>,
    #[serde(default)]
    pub qualitys: Vec<QualityInfo>,
    #[serde(rename = "_qualitys", default)]
    pub _qualitys: BTreeMap<String, QualityDetail>,
    #[serde(default, deserialize_with = "de_opt_string_or_number", skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,

    // kg
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string_or_number", skip_serializing_if = "Option::is_none")]
    pub album_audio_id: Option<String>,

    // tx
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub str_media_mid: Option<String>,
    /// tx numeric songId (`meta.id` in LX).
    #[serde(rename = "id", default, skip_serializing_if = "Option::is_none")]
    pub tx_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_mid: Option<String>,

    // mg
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copyright_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lrc_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mrc_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trc_url: Option<String>,

    // ---- 官方接口还能给的扩展元数据 ----
    // 只在「下载落盘封标签」时用：缺就 None，写标签时跳过，不影响播放与搜索。
    // 来源：wy `al.publishTime/company/size` + `no/disc`；tx `get_song_detail_yqq`；
    // kg `play/getdata` 的 `authors/album_name`。kw / mg 的网页接口没有这些字段。
    /// 曲目号（专辑内第几首）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<u32>,
    /// 专辑总曲目数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_total: Option<u32>,
    /// 碟号（多碟专辑）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc: Option<u32>,
    /// 发行日期，`YYYY-MM-DD`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// 流派。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    /// 唱片公司。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// 语种（"国语" 这类平台原文）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// 每分钟节拍数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<u32>,
    /// 专辑艺人（专辑级艺人，和歌曲艺人可能不同）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    /// 作曲。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer: Option<String>,
    /// 作词。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyricist: Option<String>,
    /// 歌曲简介 / 备注。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// 副标题 / 译名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// ReplayGain 增益（dB），tx 的 `volume.gain`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f64>,
    /// ReplayGain 峰值，tx 的 `volume.peak`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak: Option<f64>,
}

impl MusicMeta {
    /// 合并一份「详情接口」拿到的元数据：只填自己还空着的字段，不覆盖已有值。
    pub fn fill_from(&mut self, o: &MusicMeta) {
        fn pick<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
            if dst.is_none() {
                *dst = src.clone();
            }
        }
        pick(&mut self.track, &o.track);
        pick(&mut self.track_total, &o.track_total);
        pick(&mut self.disc, &o.disc);
        pick(&mut self.date, &o.date);
        pick(&mut self.genre, &o.genre);
        pick(&mut self.label, &o.label);
        pick(&mut self.language, &o.language);
        pick(&mut self.bpm, &o.bpm);
        pick(&mut self.album_artist, &o.album_artist);
        pick(&mut self.composer, &o.composer);
        pick(&mut self.lyricist, &o.lyricist);
        pick(&mut self.comment, &o.comment);
        pick(&mut self.subtitle, &o.subtitle);
        pick(&mut self.gain_db, &o.gain_db);
        pick(&mut self.peak, &o.peak);
        if self.album_name.is_empty() {
            self.album_name = o.album_name.clone();
        }
        if self.pic_url.as_deref().unwrap_or("").is_empty() {
            self.pic_url = o.pic_url.clone();
        }
    }
}

/// LX v2 `MusicInfoOnline`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MusicInfo {
    pub id: String,
    pub name: String,
    pub singer: String,
    pub source: String,
    #[serde(default)]
    pub interval: Option<String>,
    pub meta: MusicMeta,
}

impl MusicInfo {
    /// Builds an online song; `id` becomes `{source}_{song_id}` as in LX.
    pub fn online(source: &str, song_id: impl Into<String>, name: impl Into<String>, singer: impl Into<String>) -> Self {
        let song_id = song_id.into();
        MusicInfo {
            id: format!("{source}_{song_id}"),
            name: name.into(),
            singer: singer.into(),
            source: source.to_string(),
            interval: None,
            meta: MusicMeta { song_id, ..Default::default() },
        }
    }

    /// Adds a quality to both `qualitys` and `_qualitys`.
    pub fn push_quality(&mut self, ty: &str, size: Option<String>, hash: Option<String>) {
        self.meta.qualitys.push(QualityInfo { ty: ty.to_string(), size: size.clone(), hash: hash.clone() });
        self.meta._qualitys.insert(ty.to_string(), QualityDetail { size, hash });
    }

    /// LX `toOldMusicInfo`: the flat shape custom-source scripts receive as `musicInfo`.
    pub fn to_old(&self, quality: Option<&str>) -> Value {
        let m = &self.meta;
        let mut o = Map::new();
        o.insert("name".into(), json!(self.name));
        o.insert("singer".into(), json!(self.singer));
        o.insert("source".into(), json!(self.source));
        o.insert("songmid".into(), json!(m.song_id));
        o.insert("interval".into(), json!(self.interval));
        o.insert("albumName".into(), json!(m.album_name));
        o.insert("img".into(), json!(m.pic_url.clone().unwrap_or_default()));
        o.insert("typeUrl".into(), json!({}));
        o.insert("albumId".into(), json!(m.album_id));
        // CY 的 toOldMusicInfoJson 会把每一档的 `mediaInfo`（该档自己的 media mid）原样带上，
        // 有些自定义源脚本就是读 `_types[type].mediaInfo` 或者是 `types[i].mediaInfo` 来拼地址的。
        // XM 这边把档位 mid 存在 `hash` 里，所以两个键都给同一个值 —— 脚本读哪个都能拿到。
        o.insert(
            "types".into(),
            Value::Array(
                m.qualitys
                    .iter()
                    .map(|q| {
                        let mut e = Map::new();
                        e.insert("type".into(), json!(q.ty));
                        e.insert("size".into(), json!(q.size));
                        if let Some(h) = &q.hash {
                            e.insert("hash".into(), json!(h));
                            e.insert("mediaInfo".into(), json!(h));
                        }
                        Value::Object(e)
                    })
                    .collect(),
            ),
        );
        o.insert(
            "_types".into(),
            Value::Object(
                m._qualitys
                    .iter()
                    .map(|(k, d)| {
                        let mut e = Map::new();
                        e.insert("size".into(), json!(d.size));
                        if let Some(h) = &d.hash {
                            e.insert("hash".into(), json!(h));
                            e.insert("mediaInfo".into(), json!(h));
                        }
                        (k.clone(), Value::Object(e))
                    })
                    .collect(),
            ),
        );
        match self.source.as_str() {
            "kg" => {
                o.insert("hash".into(), json!(m.hash));
                o.insert("albumAudioId".into(), json!(m.album_audio_id));
            }
            "tx" => {
                // QQ 的音质是靠 media mid 区分的：母带 / 全景声这些高档位有自己独立的 mid，
                // 解析时存在 `_qualitys[那一档].hash` 里。顶层 `strMediaMid` 永远是搜索接口
                // 给的默认档 mid —— 不按请求的档位替换，脚本就算收到 "master" 也只会拼出
                // 普通档的地址（这正是「CY 能放母带、XM 只能拿到 Hi-Res」的原因）。
                // 行为对齐 CY 的 toOldMusicInfoJson：按 quality 取该档的 mediaInfo 顶上。
                let per_quality = quality
                    .and_then(|q| m._qualitys.get(q))
                    .and_then(|d| d.hash.as_deref())
                    .map(str::trim)
                    .filter(|v| !v.is_empty());
                o.insert("strMediaMid".into(), json!(per_quality.or(m.str_media_mid.as_deref())));
                o.insert("albumMid".into(), json!(m.album_mid));
                o.insert("songId".into(), json!(m.tx_id));
            }
            "mg" => {
                o.insert("copyrightId".into(), json!(m.copyright_id));
                o.insert("lrcUrl".into(), json!(m.lrc_url));
                o.insert("mrcUrl".into(), json!(m.mrc_url));
                o.insert("trcUrl".into(), json!(m.trc_url));
            }
            _ => {}
        }
        Value::Object(o)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub list: Vec<MusicInfo>,
    pub all_page: u32,
    pub total: u64,
    pub limit: u32,
    pub source: String,
}

/// `lyric` is LRC text. `tlyric` translation, `rlyric` romaji, `lxlyric` per-word
/// LX format (`[mm:ss.xxx]<offsetMs,durMs>字...`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LyricInfo {
    pub lyric: String,
    #[serde(default)]
    pub tlyric: Option<String>,
    #[serde(default)]
    pub rlyric: Option<String>,
    #[serde(default)]
    pub lxlyric: Option<String>,
}

/// A chart. `id` is `{source}__{bangid}` as in LX.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardItem {
    pub id: String,
    pub name: String,
    pub bangid: String,
    /// Cover image when the platform gives one.
    #[serde(default)]
    pub pic: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardListResult {
    pub list: Vec<MusicInfo>,
    pub total: u64,
    pub limit: u32,
    pub page: u32,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongListSort {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagGroup {
    pub name: String,
    pub list: Vec<Tag>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagsResult {
    pub hot_tag: Vec<Tag>,
    pub tags: Vec<TagGroup>,
    pub source: String,
}

/// One playlist card in the playlist square.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SongListItem {
    pub id: String,
    pub name: String,
    pub img: String,
    pub author: String,
    /// Already formatted, e.g. "12.3万".
    pub play_count: String,
    #[serde(default)]
    pub desc: Option<String>,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub time: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongListPage {
    pub list: Vec<SongListItem>,
    pub total: u64,
    pub page: u32,
    pub limit: u32,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SongListInfo {
    pub name: String,
    pub img: String,
    #[serde(default)]
    pub desc: Option<String>,
    pub author: String,
    pub play_count: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongListDetail {
    pub list: Vec<MusicInfo>,
    pub page: u32,
    pub limit: u32,
    pub total: u64,
    pub source: String,
    pub info: SongListInfo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_lx_v2_json() {
        let raw = r#"{"id":"tx_001","name":"晴天","singer":"周杰伦","source":"tx","interval":"04:29",
            "meta":{"songId":"001","albumName":"叶惠美","picUrl":null,"qualitys":[{"type":"128k","size":"4.1M"}],
            "_qualitys":{"128k":{"size":"4.1M"}},"albumId":12,"strMediaMid":"abc","id":123,"albumMid":"x"}}"#;
        let m: MusicInfo = serde_json::from_str(raw).unwrap();
        assert_eq!(m.meta.album_id.as_deref(), Some("12"));
        assert_eq!(m.meta.tx_id, Some(123));
        let old = m.to_old(None);
        assert_eq!(old["songmid"], "001");
        assert_eq!(old["songId"], 123);
        assert_eq!(old["strMediaMid"], "abc");
        // 没请求具体档位时保持默认 mid
        assert_eq!(m.to_old(Some("flac"))["strMediaMid"], "abc");
    }

    #[test]
    fn tx_master_uses_its_own_media_mid() {
        // 母带档自己带 mid（解析 vs/size_new 时写进 hash），请求母带时顶层 strMediaMid 必须是它
        let raw = r#"{"id":"tx_002","name":"某首","singer":"某人","source":"tx","interval":"04:00",
            "meta":{"songId":"002","albumName":"专辑","qualitys":[
                {"type":"320k","size":"10M"},{"type":"master","size":"139M","hash":"003MASTERmid"}],
            "_qualitys":{"320k":{"size":"10M"},"master":{"size":"139M","hash":"003MASTERmid"}},
            "strMediaMid":"003DEFAULTmid"}}"#;
        let m: MusicInfo = serde_json::from_str(raw).unwrap();
        assert_eq!(m.to_old(Some("master"))["strMediaMid"], "003MASTERmid");
        assert_eq!(m.to_old(Some("320k"))["strMediaMid"], "003DEFAULTmid");
        assert_eq!(m.to_old(None)["strMediaMid"], "003DEFAULTmid");
    }
}

/// One row of a catalogue search: an artist, an album, or a playlist.
///
/// `kind` is `artist` / `album` / `playlist`. Platforms only fill what they
/// actually return — an empty `creator` or `count` means "not provided".
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItem {
    pub id: String,
    pub name: String,
    /// artist | album | playlist
    pub kind: String,
    pub source: String,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub creator: Option<String>,
    #[serde(default)]
    pub count: Option<u64>,
    #[serde(default)]
    pub subtitle: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CatalogResult {
    pub list: Vec<CatalogItem>,
    pub total: u64,
    pub all_page: u32,
}
