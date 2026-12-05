//! Lyric parsing, ported from LX `wy/lyric.js` (`parseTools` + `fixTimeLabel`).
//!
//! NetEase sends credit lines as JSON (`{"t":0,"c":[{"tx":"作词: "},…]}`), plain LRC
//! for `lrc`/`tlyric`/`romalrc`, and per-word `yrc` lines like
//! `[startMs,durMs](wordStartMs,wordDurMs,0)字…`, which become LX `lxlyric`.

use lx_core::regex::Regex;
use lx_core::{serde_json, Value};
use std::collections::VecDeque;
use std::sync::LazyLock;

macro_rules! rx {
    ($name:ident, $re:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($re).expect("static regex"));
    };
}

rx!(LINE_TIME, r"^\[(\d+),\d+\]");
rx!(WORD_TIME, r"\(\d+,\d+,\d+\)");
rx!(WORD_TIME_CAP, r"\((\d+),(\d+),\d+\)");
rx!(TIME_MS2, r"\[\d+:\d+\.\d{2}\]");
rx!(TIME_MS3, r"\[\d+:\d+\.\d{3}\]");
rx!(TIME_TAG, r"^\[([\d:.]+)\]");
rx!(BAD_LABEL, r"\[(\d{2}:\d{2}):(\d{2})\]");
rx!(BAD_LABEL_ROMA, r"\[(\d{2}:\d{2}):(\d{2,3})\]");
rx!(ROMA_TRAILING_ZERO, r"\[(\d{2}:\d{2}\.\d{2})0\]");

#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub lyric: String,
    pub tlyric: String,
    pub rlyric: String,
    pub lxlyric: String,
}

/// `[mm:ss.xxx]` (or `[mm:ss.xx]` when `pad3` is false).
fn ms_format(t: i64, pad3: bool) -> String {
    let t = t.max(0) as u64;
    let ms = if pad3 { format!("{:03}", t % 1000) } else { format!("{:02}", (t % 1000) / 10) };
    format!("[{:02}:{:02}.{ms}]", t / 60_000, (t / 1000) % 60)
}

/// Turns JSON credit lines into timed LRC lines; other lines pass through.
fn parse_header_info(s: &str) -> Option<Vec<String>> {
    let s = s.trim().replace('\r', "");
    if s.is_empty() {
        return None;
    }
    let pad3 = TIME_MS3.is_match(&s) || !TIME_MS2.is_match(&s);
    let lines = s
        .split('\n')
        .map(|line| {
            if !line.starts_with("{\"") {
                return line.to_string();
            }
            let Ok(info) = serde_json::from_str::<Value>(line) else { return String::new() };
            match (info["t"].as_f64(), info["c"].as_array()) {
                (Some(t), Some(c)) => {
                    let text: String = c.iter().filter_map(|w| w["tx"].as_str()).collect();
                    format!("{}{text}", ms_format(t as i64, pad3))
                }
                _ => String::new(),
            }
        })
        .collect();
    Some(lines)
}

/// yrc lines -> (plain LRC, LX per-word lyric).
fn parse_yrc(lines: &[String]) -> (String, String) {
    let mut lrc = Vec::new();
    let mut lx = Vec::new();
    for line in lines {
        let line = line.trim();
        let Some(cap) = LINE_TIME.captures(line) else {
            if line.starts_with("[offset") {
                lx.push(line.to_string());
                lrc.push(line.to_string());
            }
            continue;
        };
        let Ok(start) = cap[1].parse::<i64>() else { continue };
        let tag = ms_format(start, true);
        let words = &line[cap[0].len()..];
        lrc.push(format!("{tag}{}", WORD_TIME.replace_all(words, "")));

        let times: Vec<String> = WORD_TIME_CAP
            .captures_iter(words)
            .map(|c| {
                let ws: i64 = c[1].parse().unwrap_or(0);
                format!("<{},{}>", (ws - start).max(0), &c[2])
            })
            .collect();
        if times.is_empty() {
            continue;
        }
        let new_words: String = times.iter().zip(WORD_TIME.split(words).skip(1)).map(|(t, w)| format!("{t}{w}")).collect();
        lx.push(format!("{tag}{new_words}"));
    }
    (lrc.join("\n"), lx.join("\n"))
}

/// `mm:ss.xxx` -> ms. (LX multiplies minutes by 3600000 and reads `.34` as 34 ms;
/// both only matter for its ±100 ms matching, fixed here.)
fn get_intv(s: &str) -> i64 {
    let (main, frac) = s.split_once('.').unwrap_or((s, "0"));
    let mut parts: Vec<i64> = main.split(':').map(|p| p.parse().unwrap_or(0)).collect();
    while parts.len() < 2 {
        parts.insert(0, 0);
    }
    let (m, sec) = (parts[parts.len() - 2], parts[parts.len() - 1]);
    let frac3: String = frac.chars().chain("000".chars()).take(3).collect();
    m * 60_000 + sec * 1000 + frac3.parse::<i64>().unwrap_or(0)
}

/// Re-times translation lines onto the matching (±100 ms) lines of `lrc`.
fn fix_time_tag(lrc: &str, target: &str) -> String {
    let mut lrc_lines: VecDeque<&str> = lrc.split('\n').collect();
    let mut out = Vec::new();
    for line in target.split('\n') {
        let Some(cap) = TIME_TAG.captures(line) else { continue };
        let words = &line[cap[0].len()..];
        if words.trim().is_empty() {
            continue;
        }
        let t1 = get_intv(&cap[1]);
        let mut skipped = Vec::new();
        while let Some(l) = lrc_lines.pop_front() {
            let Some(c2) = TIME_TAG.captures(l) else { continue };
            if (t1 - get_intv(&c2[1])).abs() < 100 {
                out.push(format!("{}{words}", &c2[0]).trim().to_string());
                break;
            }
            skipped.push(l);
        }
        for l in skipped.into_iter().rev() {
            lrc_lines.push_front(l);
        }
    }
    out.join("\n")
}

/// `fixTimeLabel`: `[mm:ss:xx]` -> `[mm:ss.xx]` (lx-music-mobile#370).
fn fix_time_label(lrc: &str, tlrc: Option<&str>, rlrc: Option<&str>) -> (String, Option<String>, Option<String>) {
    let new_lrc = BAD_LABEL.replace_all(lrc, "[${1}.${2}]").into_owned();
    let new_tlrc = tlrc.map(|t| BAD_LABEL.replace_all(t, "[${1}.${2}]").into_owned());
    if new_lrc != lrc || new_tlrc.as_deref() != tlrc {
        let r = rlrc.map(|r| {
            let r = BAD_LABEL_ROMA.replace_all(r, "[${1}.${2}]");
            ROMA_TRAILING_ZERO.replace_all(&r, "[${1}]").into_owned()
        });
        return (new_lrc, new_tlrc, r);
    }
    (lrc.to_string(), tlrc.map(str::to_string), rlrc.map(str::to_string))
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

/// LX `parseTools.parse` over the raw `/api/song/lyric/v1` fields.
pub fn parse(
    yrc: Option<&str>,
    ytlrc: Option<&str>,
    yromalrc: Option<&str>,
    lrc: Option<&str>,
    tlrc: Option<&str>,
    romalrc: Option<&str>,
) -> Parsed {
    let mut info = Parsed::default();
    if let Some(lines) = non_empty(yrc).and_then(parse_header_info) {
        let (lyric, lxlyric) = parse_yrc(&lines);
        if let Some(t) = non_empty(ytlrc).and_then(parse_header_info) {
            info.tlyric = fix_time_tag(&lyric, &t.join("\n"));
        }
        if let Some(r) = non_empty(yromalrc).and_then(parse_header_info) {
            info.rlyric = fix_time_tag(&lyric, &r.join("\n"));
        }
        let headers: Vec<&str> = lines.iter().map(String::as_str).filter(|l| TIME_TAG.is_match(l)).collect();
        info.lyric = format!("{}\n{lyric}", headers.join("\n"));
        info.lxlyric = lxlyric;
        return info;
    }
    let plain = |s: Option<&str>| non_empty(s).and_then(parse_header_info).map(|l| l.join("\n")).unwrap_or_default();
    info.lyric = plain(lrc);
    info.tlyric = plain(tlrc);
    info.rlyric = plain(romalrc);
    info
}

/// Full pipeline for a `/api/song/lyric/v1` response body.
pub fn from_body(body: &Value) -> Parsed {
    let get = |k: &str| body[k]["lyric"].as_str();
    let (lrc, tlrc, rlrc) = match get("lrc") {
        Some(l) => fix_time_label(l, get("tlyric"), get("romalrc")),
        None => (String::new(), get("tlyric").map(str::to_string), get("romalrc").map(str::to_string)),
    };
    parse(get("yrc"), get("ytlrc"), get("yromalrc"), Some(&lrc), tlrc.as_deref(), rlrc.as_deref())
}

/// True when some timed line carries text (NetEase often sends translations that are only time tags).
pub fn has_text(lrc: &str) -> bool {
    lrc.lines().map(str::trim).any(|l| TIME_TAG.captures(l).is_some_and(|c| !l[c[0].len()..].trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yrc_to_lx() {
        let yrc = "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"某人\"}]}\n[1000,900](1000,300,0)你(1300,300,0)好(1600,300,0)啊\n[2000,500](2000,250,0)Hi (2250,250,0)there";
        let ytlrc = "[00:01.000]Hello\n[00:02.000]你好";
        let p = parse(Some(yrc), Some(ytlrc), None, None, None, None);
        assert_eq!(p.lyric, "[00:00.000]作词: 某人\n[00:01.000]你好啊\n[00:02.000]Hi there");
        assert_eq!(p.lxlyric, "[00:01.000]<0,300>你<300,300>好<600,300>啊\n[00:02.000]<0,250>Hi <250,250>there");
        assert_eq!(p.tlyric, "[00:01.000]Hello\n[00:02.000]你好");
    }

    #[test]
    fn plain_lrc_and_labels() {
        let body = serde_json::json!({
            "lrc": {"lyric": "{\"t\":0,\"c\":[{\"tx\":\"作曲: \"},{\"tx\":\"X\"}]}\n[00:01:50]a\n[00:02:50]b"},
            "tlyric": {"lyric": "[00:01:50]A\n[00:02:50]"},
        });
        let p = from_body(&body);
        assert_eq!(p.lyric, "[00:00.00]作曲: X\n[00:01.50]a\n[00:02.50]b");
        assert_eq!(p.tlyric, "[00:01.50]A\n[00:02.50]");
        assert!(has_text(&p.tlyric));
        assert!(!has_text("[00:01.50]\n[00:02.50]"));
        assert_eq!(get_intv("01:02.5"), 62_500);
        assert_eq!(ms_format(61_050, false), "[01:01.05]");
    }
}
