//! Small helpers ported from LX Music (`src/renderer/utils/index` and `common/utils`).

use md5::{Digest, Md5};

/// Seconds -> `mm:ss` (LX `formatPlayTime`), e.g. 225 -> "03:45".
pub fn format_play_time(secs: u64) -> String {
    let m = secs / 60;
    let s = secs % 60;
    format!("{:02}:{:02}", m, s)
}

/// `mm:ss` from milliseconds.
pub fn format_play_time_ms(ms: u64) -> String {
    format_play_time(ms / 1000)
}

/// Play count -> "1.2亿" / "34.5万" / "999" (LX `formatPlayCount`).
pub fn format_play_count(n: u64) -> String {
    if n > 100_000_000 {
        format!("{}亿", trim_num(n as f64 / 100_000_000.0))
    } else if n > 10_000 {
        format!("{}万", trim_num(n as f64 / 10_000.0))
    } else {
        n.to_string()
    }
}

fn trim_num(v: f64) -> String {
    let s = format!("{:.1}", (v * 10.0).trunc() / 10.0);
    s.trim_end_matches(".0").to_string()
}

/// Bytes -> "3.56MB" style used by LX (`sizeFormate`).
pub fn size_format(size: u64) -> String {
    if size == 0 {
        return "0B".into();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let i = ((size as f64).ln() / 1024f64.ln()).floor() as usize;
    let i = i.min(units.len() - 1);
    format!("{:.2}{}", size as f64 / 1024f64.powi(i as i32), units[i])
}

/// Decodes HTML entities in names (LX `decodeName`).
pub fn decode_name(s: &str) -> String {
    html_escape::decode_html_entities(s).replace('\u{a0}', " ")
}

/// Joins singer names with "、" like LX `formatSingerName`.
pub fn join_singers<I: IntoIterator<Item = S>, S: AsRef<str>>(names: I) -> String {
    names
        .into_iter()
        .map(|s| decode_name(s.as_ref()))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("、")
}

pub fn md5_hex(s: impl AsRef<[u8]>) -> String {
    hex::encode(Md5::digest(s.as_ref()))
}

pub fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helpers() {
        assert_eq!(format_play_time(225), "03:45");
        assert_eq!(format_play_count(123_456), "12.3万");
        assert_eq!(format_play_count(250_000_000), "2.5亿");
        assert_eq!(decode_name("Tom &amp; Jerry"), "Tom & Jerry");
        assert_eq!(join_singers(["A", "B"]), "A、B");
    }
}
