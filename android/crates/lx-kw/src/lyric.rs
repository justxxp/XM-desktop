//! Kuwo lyric decoding, ported from LX `kw/lyric.js` and `lrcTools` / `decodeLyric` in `kw/util.js`.
//!
//! `mlyric.kuwo.cn` answers `TP=content\r\n...\r\n\r\n` + zlib data. With `lrcx=1` the inflated
//! text is base64 of the LRC XOR-ed with `yeelion`. Each line carries per-word tags
//! `<a,b>` that are decoded with the `[kuwo:NNN]` (octal) header into LX `<startMs,durMs>`.
//! Translations come as a second line sharing the *next* line's timestamp.

use base64::engine::{general_purpose::GeneralPurpose, DecodePaddingMode, GeneralPurposeConfig};
use base64::{alphabet, Engine};
use flate2::read::ZlibDecoder;
use lx_core::regex::Regex;
use lx_core::util::decode_name;
use lx_core::{bail, Context, LyricInfo, Result};
use once_cell::sync::Lazy;
use std::collections::HashSet;
use std::io::Read;

fn re(s: &str) -> Regex {
    Regex::new(s).expect("static regex")
}

static TIME_EXP: Lazy<Regex> = Lazy::new(|| re(r"^\[([\d:.]*)\]"));
static EXIST_TIME: Lazy<Regex> = Lazy::new(|| re(r"\[\d{1,2}:.*\d{1,4}\]"));
static LYRICX_TAG: Lazy<Regex> = Lazy::new(|| re(r"^<-?\d+,-?\d+>"));
static TWO_DIGIT_MS: Lazy<Regex> = Lazy::new(|| re(r"\.\d\d$"));
static WORD_LINE: Lazy<Regex> = Lazy::new(|| re(r"^(\[\d{1,2}:.*\d{1,4}\])\s*(\S+(?:\s+\S+)*)?\s*"));
static TAG_LINE: Lazy<Regex> = Lazy::new(|| re(r"\[(ver|ti|ar|al|offset|by|kuwo):\s*(\S+(?:\s+\S+)*)\s*\]"));
static WORD_TIME: Lazy<Regex> = Lazy::new(|| re(r"<(-?\d+),(-?\d+)(?:,-?\d+)?>"));
static NEWLINE: Lazy<Regex> = Lazy::new(|| re(r"\r\n|\r|\n"));

/// Node's `Buffer.from(s, 'base64')` is lenient about padding and whitespace.
const B64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);
const XOR_KEY: &[u8] = b"yeelion";

/// `decodeLyric(raw, true)`: response bytes -> LRCX text.
pub fn decode_lyric(raw: &[u8]) -> Result<String> {
    if raw.len() < 10 || !raw[..10].eq_ignore_ascii_case(b"tp=content") {
        bail!("kw lyric: unexpected response");
    }
    let start = raw.windows(4).position(|w| w == b"\r\n\r\n").context("kw lyric: no body")? + 4;
    let mut inflated = Vec::new();
    ZlibDecoder::new(&raw[start..]).read_to_end(&mut inflated).context("kw lyric: inflate")?;
    let b64: Vec<u8> = inflated.into_iter().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut data = B64.decode(b64).context("kw lyric: base64")?;
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= XOR_KEY[i % XOR_KEY.len()];
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

struct Line {
    time: String,
    text: String,
}

/// `sortLrcArr`: a repeated timestamp means the previous line was a translation.
fn sort_lrc_arr(arr: Vec<Line>) -> Result<(Vec<Line>, Vec<Line>)> {
    let mut seen = HashSet::new();
    let (mut lrc, mut lrc_t): (Vec<Line>, Vec<Line>) = (vec![], vec![]);
    let mut is_lyricx = false;
    for item in arr {
        let tagged = LYRICX_TAG.is_match(&item.text);
        if seen.contains(&item.time) {
            if lrc.len() < 2 {
                continue;
            }
            if let Some(mut t) = lrc.pop() {
                t.time = lrc.last().map(|l| l.time.clone()).unwrap_or_default();
                lrc_t.push(t);
            }
            lrc.push(item);
        } else {
            seen.insert(item.time.clone());
            lrc.push(item);
        }
        is_lyricx |= tagged;
    }
    if !is_lyricx && lrc_t.len() as f64 > lrc.len() as f64 * 0.3 && lrc.len() as i64 - lrc_t.len() as i64 > 6 {
        bail!("kw lyric: translation layout not recognised");
    }
    Ok((lrc, lrc_t))
}

fn transform_lrc(tags: &[String], lines: &[Line]) -> String {
    let body: String = lines.iter().map(|l| format!("[{}]{}\n", l.time, l.text)).collect();
    format!("{}\n{}", tags.join("\n"), body)
}

/// `parseLrc` + the tail of `getLyric`: LRCX text -> `LyricInfo`.
pub fn parse(text: &str) -> Result<LyricInfo> {
    let mut tags = vec![];
    let mut lines = vec![];
    for raw in NEWLINE.split(text) {
        let line = raw.trim();
        if let Some(c) = TIME_EXP.captures(line) {
            let mut time = c[1].to_string();
            if TWO_DIGIT_MS.is_match(&time) {
                time.push('0');
            }
            lines.push(Line { time, text: line[c[0].len()..].trim().to_string() });
        } else if TAG_LINE.is_match(line) {
            tags.push(line.to_string());
        }
    }
    let (lrc, lrc_t) = sort_lrc_arr(lines)?;
    let lyric = decode_name(&transform_lrc(&tags, &lrc));
    let tlyric = (!lrc_t.is_empty())
        .then(|| WORD_TIME.replace_all(&decode_name(&transform_lrc(&tags, &lrc_t)), "").into_owned());
    let lxlyric = parse_lx(&lyric).ok().filter(|s| !s.is_empty());
    let lyric = WORD_TIME.replace_all(&lyric, "").into_owned();
    if !EXIST_TIME.is_match(&lyric) {
        bail!("kw lyric: no timed lines");
    }
    Ok(LyricInfo { lyric, tlyric, rlyric: None, lxlyric })
}

#[derive(Clone)]
struct Word {
    start: i64,
    end: i64,
    time_str: String,
    new_time_str: Option<String>,
}

/// `lrcTools`: converts kuwo word tags into LX `<startMs,durMs>` tags.
struct LxParser {
    offset: i64,
    offset2: i64,
    ok: bool,
    lines: Vec<String>,
    tags: Vec<String>,
}

/// JS `parseInt(s, 8)`: leading octal digits, `None` for NaN.
fn parse_octal(s: &str) -> Option<i64> {
    let digits: String = s.trim_start().chars().take_while(|c| ('0'..='7').contains(c)).collect();
    i64::from_str_radix(&digits, 8).ok()
}

impl LxParser {
    fn word_info(&self, a: i64, b: i64, prev: Option<&mut Word>) -> Word {
        let start = ((a + b) as f64 / (self.offset * 2) as f64).abs().trunc() as i64;
        let end = ((a - b) as f64 / (self.offset2 * 2) as f64).abs().trunc() as i64 + start;
        if let Some(p) = prev {
            if start < p.end {
                p.end = start;
                if p.start > p.end {
                    p.start = p.end;
                }
                p.new_time_str = Some(format!("<{},{}>", p.start, p.end - p.start));
            }
        }
        Word { start, end, time_str: format!("<{},{}>", start, end - start), new_time_str: None }
    }

    fn parse_line(&mut self, line: &str) {
        if line.encode_utf16().count() < 6 {
            return;
        }
        if let Some(c) = WORD_LINE.captures(line) {
            let time = c[1].to_string();
            let mut words = c.get(2).map(|m| m.as_str().to_string()).unwrap_or_default();
            let tags: Vec<(String, i64, i64)> = WORD_TIME
                .captures_iter(&words)
                .map(|m| (m[0].to_string(), m[1].parse().unwrap_or(0), m[2].parse().unwrap_or(0)))
                .collect();
            if tags.is_empty() {
                return;
            }
            let mut prev: Option<Word> = None;
            for (tag, a, b) in tags {
                let info = self.word_info(a, b, prev.as_mut());
                words = words.replacen(&tag, &info.time_str, 1);
                if let Some(p) = &prev {
                    if let Some(n) = &p.new_time_str {
                        words = words.replacen(&p.time_str, n, 1);
                    }
                }
                prev = Some(info);
            }
            self.lines.push(time + &words);
            return;
        }
        let Some(c) = TAG_LINE.captures(line) else { return };
        if &c[1] == "kuwo" {
            let mut content = &c[2];
            if let Some(i) = content.find("][") {
                content = &content[..i];
            }
            match parse_octal(content) {
                Some(v) if v / 10 != 0 && v % 10 != 0 => {
                    self.offset = v / 10;
                    self.offset2 = v % 10;
                }
                _ => self.ok = false,
            }
        } else {
            self.tags.push(line.to_string());
        }
    }
}

/// `lrcTools.parse`: LRCX -> LX per-word lyric. Empty string when no line has word tags.
pub fn parse_lx(lrc: &str) -> Result<String> {
    let mut p = LxParser { offset: 1, offset2: 1, ok: true, lines: vec![], tags: vec![] };
    for line in NEWLINE.split(lrc) {
        if !p.ok {
            bail!("kw lxlyric: bad [kuwo] header");
        }
        p.parse_line(line);
    }
    if p.lines.is_empty() {
        return Ok(String::new());
    }
    let body = p.lines.join("\n");
    Ok(if p.tags.is_empty() { body } else { format!("{}\n{}", p.tags.join("\n"), body) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_words_and_translation() {
        let src = "[kuwo:027]\n[ti:Lemon]\n[by:]\n[00:01.547]<1131,-1131>夢<1423,85>な\n\
                   [00:02.880]<0,0>如<0,0>果\n[00:02.880]<912,-912>ど<1664,-448>れ\n[00:06.88]<0,0>那";
        let info = parse(src).expect("parse");
        assert!(info.lyric.contains("[00:01.547]夢な"));
        assert!(info.lyric.contains("[00:02.880]どれ"));
        assert!(!info.lyric.contains('<'));
        // translation of line 1 moves back to line 1's time
        assert!(info.tlyric.as_deref().unwrap_or_default().contains("[00:01.547]如果"));
        let lx = info.lxlyric.expect("lxlyric");
        // offset 2/3: <1131,-1131> -> start 0, end 2262/6 = 377
        assert!(lx.contains("[00:01.547]<0,377>夢"), "{lx}");
        assert!(!lx.contains("[kuwo"));
    }
}
