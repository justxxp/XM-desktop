//! Kugou lyrics: search + download (`kg/lyric.js`) and the KRC decrypt/parse
//! (`common/utils/lyricUtils/kg.js`).

use crate::{retry, KG_HEADERS};
use base64::{
    alphabet,
    engine::{general_purpose::GeneralPurpose, DecodePaddingMode, GeneralPurposeConfig},
    Engine,
};
use lx_core::http::{get_json, ValueExt};
use lx_core::regex::{Captures, Regex};
use lx_core::util::decode_name;
use lx_core::*;
use std::io::Read;
use std::sync::LazyLock;

/// Node's `Buffer.from(s, 'base64')` accepts missing padding; so do we.
const B64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// https://github.com/lyswhut/lx-music-desktop/issues/296#issuecomment-683285784
const KRC_KEY: [u8; 16] =
    [0x40, 0x47, 0x61, 0x77, 0x5e, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2d, 0xce, 0xd2, 0x6e, 0x69];

static HEAD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^.*\[id:\$(?-u:\w)+\]\n").expect("regex"));
static LANG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[language:([A-Za-z0-9_=\\/+]+)\]").expect("regex"));
static LANG_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[language:[A-Za-z0-9_=\\/+]+\]\n").expect("regex"));
static LINE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[((\d+),\d+)\](.*)").expect("regex"));
static WORD3_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(\d+,\d+),\d+>").expect("regex"));
static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<\d+,\d+>").expect("regex"));

/// `mm:ss` (or `h:mm:ss`) -> seconds, like LX `getIntv`.
fn interval_secs(interval: &str) -> u64 {
    interval
        .split(':')
        .rev()
        .zip([1u64, 60, 3600])
        .map(|(p, unit)| p.trim().parse::<f64>().unwrap_or(0.0) as u64 * unit)
        .sum()
}

pub async fn get_lyric(info: &MusicInfo) -> Result<LyricInfo> {
    let hash = info
        .meta
        .hash
        .clone()
        .filter(|h| !h.is_empty())
        .or_else(|| info.meta.qualitys.iter().find_map(|q| q.hash.clone().filter(|h| !h.is_empty())))
        .context("kg lyric: song has no hash")?;
    let secs = info.interval.as_deref().map(interval_secs).unwrap_or(0);
    let url = format!(
        "http://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}&hash={hash}&timelength={secs}&lrctxt=1",
        urlencoding::encode(&info.name)
    );
    let body = retry(3, || get_json(&url, &KG_HEADERS)).await.context("kg lyric search")?;
    let cand =
        body.get("candidates").and_then(Value::as_array).and_then(|c| c.first()).context("kg lyric: no candidates")?;
    let fmt = if cand.u("krctype") == 1 && cand.u("contenttype") != 1 { "krc" } else { "lrc" };
    let url = format!(
        "http://lyrics.kugou.com/download?ver=1&client=pc&id={}&accesskey={}&fmt={fmt}&charset=utf8",
        cand.s("id"),
        cand.s("accesskey")
    );
    let body = retry(3, || get_json(&url, &KG_HEADERS)).await.context("kg lyric download")?;
    let content = body.s("content");
    match body.s("fmt").as_str() {
        "krc" => decode_krc(&content),
        "lrc" => Ok(LyricInfo {
            lyric: String::from_utf8_lossy(&B64.decode(content.trim()).context("kg lrc base64")?).into_owned(),
            ..Default::default()
        }),
        other => bail!("kg lyric: unknown format {other:?}"),
    }
}

/// base64 -> drop the `krc1` magic -> XOR with the key -> zlib inflate -> parse.
pub fn decode_krc(content: &str) -> Result<LyricInfo> {
    let mut buf = B64.decode(content.trim()).context("krc base64")?;
    if buf.len() <= 4 {
        bail!("krc: empty content");
    }
    let mut data = buf.split_off(4);
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= KRC_KEY[i % 16];
    }
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(&data[..]).read_to_string(&mut text).context("krc inflate")?;
    Ok(parse_krc(&text))
}

fn opt(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

/// Port of LX `parseLyric`: KRC text -> LRC, per-word LX lyric, translation and romaji.
pub fn parse_krc(raw: &str) -> LyricInfo {
    let mut s = raw.replace('\r', "");
    s = HEAD_RE.replace(&s, "").into_owned();

    // `[language:base64]` holds `{content:[{type:0 romaji|1 translation, lyricContent:[[word,...],...]}]}`.
    let mut rlyric: Option<Vec<Vec<String>>> = None;
    let mut tlyric: Option<Vec<Vec<String>>> = None;
    if let Some(b64) = LANG_RE.captures(&s).map(|c| c[1].to_string()) {
        s = LANG_LINE_RE.replace(&s, "").into_owned();
        let json = B64.decode(&b64).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        for item in json.as_ref().and_then(|j| j["content"].as_array()).into_iter().flatten() {
            let lines = item["lyricContent"].as_array().map(|rows| {
                rows.iter()
                    .map(|r| r.as_array().into_iter().flatten().filter_map(|w| w.as_str().map(String::from)).collect())
                    .collect::<Vec<Vec<String>>>()
            });
            match item.u("type") {
                0 => rlyric = lines,
                1 => tlyric = lines,
                _ => {}
            }
        }
    }

    let (mut r_out, mut t_out) = (Vec::new(), Vec::new());
    let mut i = 0usize;
    let lx = LINE_RE.replace_all(&s, |c: &Captures| {
        let ms: u64 = c[2].parse().unwrap_or(0);
        let time = format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000);
        for (src, out) in [(&rlyric, &mut r_out), (&tlyric, &mut t_out)] {
            if let Some(src) = src {
                out.push(format!("[{time}]{}", src.get(i).map(|w| w.concat()).unwrap_or_default()));
            }
        }
        i += 1;
        format!("[{time}]{}", &c[3])
    });
    let lxlyric = decode_name(&WORD3_RE.replace_all(&lx, "<$1>"));
    let lyric = WORD_RE.replace_all(&lxlyric, "").into_owned();
    LyricInfo {
        lyric,
        tlyric: opt(decode_name(&t_out.join("\n"))),
        rlyric: opt(decode_name(&r_out.join("\n"))),
        lxlyric: opt(lxlyric),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_krc_text() {
        let lang = B64.encode(r#"{"content":[{"type":1,"lyricContent":[["Hello"],["World"]]}]}"#);
        let krc = format!(
            "[id:$00000000]\n[ar:A]\n[language:{lang}]\n[1313,1122]<0,187,0>作<187,187,0>曲\n[61500,900]<0,450,0>你&amp;<450,450,0>我\n"
        );
        let l = parse_krc(&krc);
        assert_eq!(l.lyric, "[ar:A]\n[00:01.313]作曲\n[01:01.500]你&我\n");
        assert_eq!(
            l.lxlyric.as_deref(),
            Some("[ar:A]\n[00:01.313]<0,187>作<187,187>曲\n[01:01.500]<0,450>你&<450,450>我\n")
        );
        assert_eq!(l.tlyric.as_deref(), Some("[00:01.313]Hello\n[01:01.500]World"));
        assert_eq!(l.rlyric, None);
        assert_eq!(interval_secs("04:29"), 269);
    }
}
