//! QRC / LRC parsing, ported from `parseTools` in LX `tx/lyric.js`.

use lx_core::regex::Regex;
use lx_core::LyricInfo;
use once_cell::sync::Lazy;

static LINE_TIME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\[(\d+),\d+\]").expect("regex"));
static LINE_TIME2: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\[([\d:.]+)\]").expect("regex"));
static WORD_TIME: Lazy<Regex> = Lazy::new(|| Regex::new(r"\((\d+),(\d+)\)").expect("regex"));
static TAG_HEAD: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^[\s\S]*?LyricContent=""#).expect("regex"));
static TAG_TAIL: Lazy<Regex> = Lazy::new(|| Regex::new(r#""/>[\s\S]*$"#).expect("regex"));

/// `[mm:ss.mmm]` from milliseconds.
fn ms_format(ms: u64) -> String {
    format!("[{:02}:{:02}.{:03}]", ms / 60_000, (ms / 1000) % 60, ms % 1000)
}

/// Strips the QRC XML wrapper (`<Lyric_1 LyricContent="..."/>`). Attribute
/// entities are decoded only when the wrapper was present.
fn remove_tag(s: &str) -> String {
    if !TAG_HEAD.is_match(s) {
        return s.to_string();
    }
    let inner = TAG_TAIL.replace(&TAG_HEAD.replace(s, ""), "").into_owned();
    lx_core::util::decode_name(&inner)
}

fn split_lines(lrc: &str) -> Vec<String> {
    lrc.trim().replace('\r', "").split('\n').map(|l| l.trim().to_string()).collect()
}

/// Returns (lrc, lxlyric).
fn parse_lyric(lrc: &str) -> (String, String) {
    let mut lx_lines = Vec::new();
    let mut lrc_lines = Vec::new();
    for line in split_lines(lrc) {
        let Some(cap) = LINE_TIME.captures(&line) else {
            if line.starts_with("[offset") {
                lx_lines.push(line.clone());
                lrc_lines.push(line.clone());
            }
            if LINE_TIME2.is_match(&line) {
                lrc_lines.push(line);
            }
            continue;
        };
        let Ok(start) = cap[1].parse::<u64>() else { continue };
        let start_str = ms_format(start);
        let words = &line[cap[0].len()..];
        lrc_lines.push(format!("{start_str}{}", WORD_TIME.replace_all(words, "")));

        let times: Vec<String> = WORD_TIME
            .captures_iter(words)
            .map(|c| {
                let t: u64 = c[1].parse().unwrap_or(0);
                format!("<{},{}>", t.saturating_sub(start), &c[2])
            })
            .collect();
        if times.is_empty() {
            continue;
        }
        let word_arr: Vec<&str> = WORD_TIME.split(words).collect();
        let new_words: String = times
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{t}{}", word_arr.get(i).copied().unwrap_or("")))
            .collect();
        lx_lines.push(format!("{start_str}{new_words}"));
    }
    (lrc_lines.join("\n"), lx_lines.join("\n"))
}

/// Romaji QRC -> LRC lines (word timings dropped).
fn parse_rlyric(lrc: &str) -> String {
    split_lines(lrc)
        .iter()
        .filter_map(|line| {
            let cap = LINE_TIME.captures(line)?;
            let start: u64 = cap[1].parse().ok()?;
            Some(format!("{}{}", ms_format(start), WORD_TIME.replace_all(&line[cap[0].len()..], "")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// LX `getIntv` (the minute factor is LX's own; only used for comparisons).
fn get_intv(interval: &str) -> i64 {
    if interval.is_empty() {
        return 0;
    }
    let mut s = interval.to_string();
    if !s.contains('.') {
        s.push_str(".0");
    }
    let mut arr: Vec<&str> = s.split([':', '.']).collect();
    while arr.len() < 3 {
        arr.insert(0, "0");
    }
    let n = |x: &str| x.parse::<i64>().unwrap_or(0);
    n(arr[0]) * 3_600_000 + n(arr[1]) * 1000 + n(arr[2])
}

/// Re-times each line of `other` to the matching (within 100 ms) line of `lrc`.
fn fix_time_tag(other: &str, lrc: &str, pad_ms: bool) -> String {
    let mut lrc_lines = lrc.split('\n');
    let mut out = Vec::new();
    for line in other.split('\n') {
        let Some(cap) = LINE_TIME2.captures(line) else { continue };
        let words = &line[cap[0].len()..];
        // QQ marks untranslated lines with "//".
        if words.trim().is_empty() || words.trim() == "//" {
            continue;
        }
        let mut time = cap[1].to_string();
        if pad_ms {
            if let Some((_, frac)) = time.split_once('.') {
                let pad = 3usize.saturating_sub(frac.len());
                time.push_str(&"0".repeat(pad));
            }
        }
        let t1 = get_intv(&time);
        for lrc_line in lrc_lines.by_ref() {
            let Some(lc) = LINE_TIME2.captures(lrc_line) else { continue };
            if (t1 - get_intv(&lc[1])).abs() < 100 {
                out.push(format!("{}{words}", &lc[0]));
                break;
            }
        }
    }
    out.join("\n")
}

/// Builds `LyricInfo` from decrypted lyric / translation / romaji text.
pub fn parse(lrc: &str, tlrc: &str, rlrc: &str) -> LyricInfo {
    let (lyric, lxlyric) = if lrc.is_empty() { Default::default() } else { parse_lyric(&remove_tag(lrc)) };
    let rlyric = if rlrc.is_empty() { String::new() } else { fix_time_tag(&parse_rlyric(&remove_tag(rlrc)), &lyric, false) };
    let tlyric = if tlrc.is_empty() { String::new() } else { fix_time_tag(tlrc, &lyric, true) };
    let some = |s: String| (!s.trim().is_empty()).then_some(s);
    LyricInfo {
        lxlyric: if lxlyric.contains('<') { Some(lxlyric) } else { None },
        lyric,
        tlyric: some(tlyric),
        rlyric: some(rlyric),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qrc_to_lrc_and_lx() {
        let qrc = "<?xml version=\"1.0\"?><QrcInfos><LyricInfo><Lyric_1 LyricType=\"1\" LyricContent=\"[ti:x]\n[1000,2000]故(1000,500)事(1500,500)的(2000,1000)\n[3500,500]&apos;(3500,500)\"/></LyricInfo></QrcInfos>";
        let tl = "[00:00.50]//\n[00:01.00]the story\n[00:03.5]'";
        let info = parse(qrc, tl, "");
        assert_eq!(info.lyric, "[00:01.000]故事的\n[00:03.500]'");
        assert_eq!(info.lxlyric.as_deref(), Some("[00:01.000]<0,500>故<500,500>事<1000,1000>的\n[00:03.500]<0,500>'"));
        assert_eq!(info.tlyric.as_deref(), Some("[00:01.000]the story\n[00:03.500]'"));
        assert_eq!(ms_format(61_005), "[01:01.005]");
    }
}
