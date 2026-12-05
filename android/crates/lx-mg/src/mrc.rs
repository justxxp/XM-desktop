//! MRC (per-word) lyrics: XXTEA-style decryption from LX `mg/utils/mrc.js` and the
//! line parser from `mg/lyric.js`.

use lx_core::regex::Regex;
use lx_core::{Context, Result};
use std::sync::LazyLock;

const DELTA: i64 = 2_654_435_769;
const MIN_LENGTH: usize = 32;
// Derived from 'karakal@123Qcomyidongtiantianhaoting'; only the first four are reachable.
const KEY: [i64; 4] = [27303562373562475, 18014862372307051, 22799692160172081, 34058940340699235];

/// Decrypts the hex body of an `.mrc` file. Short input is returned unchanged, as in LX.
pub fn decrypt(data: &str) -> Result<String> {
    let data = data.trim();
    if data.len() < MIN_LENGTH {
        return Ok(data.to_string());
    }
    let mut longs = data
        .as_bytes()
        .chunks_exact(16)
        .map(|c| {
            let s = std::str::from_utf8(c).ok()?;
            u64::from_str_radix(s, 16).ok().map(|n| n as i64)
        })
        .collect::<Option<Vec<i64>>>()
        .context("mrc: body is not hex")?;
    tea_decrypt(&mut longs);
    let units: Vec<u16> = longs
        .iter()
        .flat_map(|l| l.to_le_bytes())
        .collect::<Vec<u8>>()
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    Ok(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
}

fn tea_decrypt(data: &mut [i64]) {
    let n = data.len();
    if n == 0 {
        return;
    }
    let len = n as i64;
    let mix = |y: i64, z: i64, sum: i64, k: i64| -> i64 {
        (y ^ sum).wrapping_add(z ^ k) ^ ((z >> 5) ^ (y << 2)).wrapping_add((y >> 3) ^ (z << 4))
    };
    let mut y = data[0];
    let mut sum = (6 + 52 / len).wrapping_mul(DELTA);
    while sum != 0 {
        let e = 3 & (sum >> 2);
        let mut p = len - 1;
        while p > 0 {
            let z = data[(p - 1) as usize];
            y = data[p as usize].wrapping_sub(mix(y, z, sum, KEY[((3 & p) ^ e) as usize]));
            data[p as usize] = y;
            p -= 1;
        }
        let z = data[n - 1];
        y = data[0].wrapping_sub(mix(y, z, sum, KEY[e as usize]));
        data[0] = y;
        sum = sum.wrapping_sub(DELTA);
    }
}

static LINE_TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\[(\d+),\d+\]").expect("regex"));
static WORD_TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\((\d+),(\d+)\)").expect("regex"));

/// Parses decrypted MRC into (plain LRC, LX per-word lyric).
/// MRC lines look like `[startMs,durMs]字(startMs,durMs)字(startMs,durMs)`.
pub fn parse(text: &str) -> (String, String) {
    let text = text.replace('\r', "");
    let mut lrc = Vec::new();
    let mut lx = Vec::new();
    for line in text.split('\n') {
        if line.chars().count() < 6 {
            continue;
        }
        let Some(caps) = LINE_TIME.captures(line) else { continue };
        let Ok(start) = caps[1].parse::<i64>() else { continue };
        let time = format!("{:02}:{:02}.{:03}", start / 1000 / 60, start / 1000 % 60, start % 1000);
        let words = &line[caps[0].len()..];
        lrc.push(format!("[{time}]{}", WORD_TIME.replace_all(words, "")));

        let times: Vec<String> = WORD_TIME
            .captures_iter(words)
            .map(|c| format!("<{},{}>", c[1].parse::<i64>().unwrap_or(0) - start, &c[2]))
            .collect();
        if times.is_empty() {
            continue;
        }
        let parts: Vec<&str> = WORD_TIME.split(words).collect();
        let body: String =
            times.iter().enumerate().map(|(i, t)| format!("{t}{}", parts.get(i).copied().unwrap_or(""))).collect();
        lx.push(format!("[{time}]{body}"));
    }
    (lrc.join("\n"), lx.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_line() {
        let (lrc, lx) = parse("[29360,850]在(29360,200)我(29560,150)地盘(29710,500)\n[ti:x]");
        assert_eq!(lrc, "[00:29.360]在我地盘");
        assert_eq!(lx, "[00:29.360]<0,200>在<200,150>我<350,500>地盘");
    }

    #[test]
    fn tea_roundtrip_shape() {
        // Short input passes through untouched.
        assert_eq!(decrypt("abc").unwrap(), "abc");
    }
}
