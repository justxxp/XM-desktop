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
    }
}
