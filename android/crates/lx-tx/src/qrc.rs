//! QRC lyric decryption (3DES-ECB + zlib), ported 1:1 from LX `tx/qrcDecode.js`.
//!
//! The DES here is a non-standard variant: S2[23]=15 and S4[53]=10 differ from
//! standard DES, and bit addressing treats each 32-bit half as little-endian.
//! Do not swap in a stock DES implementation.

use flate2::{Decompress, FlushDecompress, Status};

const SBOX: [[u8; 64]; 8] = [
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11, 9, 5, 3, 8,
        4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9, 1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 15, 12, 0, 1, 10, 6, 9, 11, 5,
        0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15, 4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12, 11, 15, 1,
        13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6, 9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1, 10, 14, 9,
        10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 10, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10, 3, 9, 8, 6,
        4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14, 2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0, 11, 3, 8,
        9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5, 15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2, 15, 8, 6,
        1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4, 10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0, 14, 9, 2,
        7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10, 8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

const KEY_RND_SHIFT: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
const KEY_PERM_C: [u32; 28] = [
    56, 48, 40, 32, 24, 16, 8, 0, 57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35,
];
const KEY_PERM_D: [u32; 28] = [
    62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 60, 52, 44, 36, 28, 20, 12, 4, 27, 19, 11, 3,
];
const KEY_COMPRESSION: [u32; 48] = [
    13, 16, 10, 23, 0, 4, 2, 27, 14, 5, 20, 9, 22, 18, 11, 3, 25, 7, 15, 6, 26, 19, 12, 1, 40, 51, 30, 36, 46, 54,
    29, 39, 50, 44, 32, 47, 43, 48, 38, 55, 33, 52, 45, 41, 49, 35, 28, 31,
];
/// Initial permutation source bits, output bit 31 down to 0.
const IP_S0: [u32; 32] = [
    57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61, 53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31,
    23, 15, 7,
];
const IP_S1: [u32; 32] = [
    56, 48, 40, 32, 24, 16, 8, 0, 58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30,
    22, 14, 6,
];
/// P permutation of the round function: (source bit, target bit).
const P_PERM: [(u32, u32); 32] = [
    (15, 0), (6, 1), (19, 2), (20, 3), (28, 4), (11, 5), (27, 6), (16, 7), (0, 8), (14, 9), (22, 10), (25, 11),
    (4, 12), (17, 13), (30, 14), (9, 15), (1, 16), (7, 17), (23, 18), (13, 19), (31, 20), (26, 21), (2, 22),
    (8, 23), (18, 24), (12, 25), (29, 26), (5, 27), (21, 28), (10, 29), (3, 30), (24, 31),
];

/// QRC key `!@#)(*$%123ZXC!@!@#)(NHL`.
const QRC_KEY: &[u8; 24] = b"!@#)(*$%123ZXC!@!@#)(NHL";

type Schedule = [[u8; 6]; 16];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Encrypt,
    Decrypt,
}

fn bitnum(a: &[u8], b: u32, c: u32) -> u32 {
    let idx = ((b / 32) * 4 + 3 - (b % 32) / 8) as usize;
    (((a[idx] as u32) >> (7 - (b % 8))) & 1) << c
}

fn bitnum_intr(a: u32, b: u32, c: u32) -> u32 {
    ((a >> (31 - b)) & 1) << c
}

fn bitnum_intl(a: u32, b: u32, c: u32) -> u32 {
    (a.wrapping_shl(b) & 0x8000_0000) >> c
}

fn sbox_bit(a: u8) -> usize {
    ((a & 32) | ((a & 31) >> 1) | ((a & 1) << 4)) as usize
}

fn initial_permutation(input: &[u8]) -> (u32, u32) {
    let mut s0 = 0;
    let mut s1 = 0;
    for i in 0..32 {
        s0 |= bitnum(input, IP_S0[i], 31 - i as u32);
        s1 |= bitnum(input, IP_S1[i], 31 - i as u32);
    }
    (s0, s1)
}

fn inverse_permutation(s0: u32, s1: u32, out: &mut [u8; 8]) {
    for (idx, n) in [(3, 7), (2, 6), (1, 5), (0, 4), (7, 3), (6, 2), (5, 1), (4, 0)] {
        out[idx] = (bitnum_intr(s1, n, 7)
            | bitnum_intr(s0, n, 6)
            | bitnum_intr(s1, n + 8, 5)
            | bitnum_intr(s0, n + 8, 4)
            | bitnum_intr(s1, n + 16, 3)
            | bitnum_intr(s0, n + 16, 2)
            | bitnum_intr(s1, n + 24, 1)
            | bitnum_intr(s0, n + 24, 0)) as u8;
    }
}

fn des_f(state: u32, key: &[u8; 6]) -> u32 {
    let t1 = bitnum_intl(state, 31, 0)
        | ((state & 0xF000_0000) >> 1)
        | bitnum_intl(state, 4, 5)
        | bitnum_intl(state, 3, 6)
        | ((state & 0x0F00_0000) >> 3)
        | bitnum_intl(state, 8, 11)
        | bitnum_intl(state, 7, 12)
        | ((state & 0x00F0_0000) >> 5)
        | bitnum_intl(state, 12, 17)
        | bitnum_intl(state, 11, 18)
        | ((state & 0x000F_0000) >> 7)
        | bitnum_intl(state, 16, 23);
    let t2 = bitnum_intl(state, 15, 0)
        | ((state & 0x0000_F000) << 15)
        | bitnum_intl(state, 20, 5)
        | bitnum_intl(state, 19, 6)
        | ((state & 0x0000_0F00) << 13)
        | bitnum_intl(state, 24, 11)
        | bitnum_intl(state, 23, 12)
        | ((state & 0x0000_00F0) << 11)
        | bitnum_intl(state, 28, 17)
        | bitnum_intl(state, 27, 18)
        | ((state & 0x0000_000F) << 9)
        | bitnum_intl(state, 0, 23);

    let mut l = [(t1 >> 24) as u8, (t1 >> 16) as u8, (t1 >> 8) as u8, (t2 >> 24) as u8, (t2 >> 16) as u8, (t2 >> 8) as u8];
    for (b, k) in l.iter_mut().zip(key) {
        *b ^= k;
    }
    let sb = |i: usize, v: u8| SBOX[i][sbox_bit(v)] as u32;
    let s = (sb(0, l[0] >> 2) << 28)
        | (sb(1, ((l[0] & 0x03) << 4) | (l[1] >> 4)) << 24)
        | (sb(2, ((l[1] & 0x0F) << 2) | (l[2] >> 6)) << 20)
        | (sb(3, l[2] & 0x3F) << 16)
        | (sb(4, l[3] >> 2) << 12)
        | (sb(5, ((l[3] & 0x03) << 4) | (l[4] >> 4)) << 8)
        | (sb(6, ((l[4] & 0x0F) << 2) | (l[5] >> 6)) << 4)
        | sb(7, l[5] & 0x3F);

    P_PERM.iter().fold(0, |acc, &(b, c)| acc | bitnum_intl(s, b, c))
}

fn des_crypt(input: &[u8], schedule: &Schedule, out: &mut [u8; 8]) {
    let (mut s0, mut s1) = initial_permutation(input);
    for key in &schedule[..15] {
        let prev = s1;
        s1 = des_f(s1, key) ^ s0;
        s0 = prev;
    }
    s0 ^= des_f(s1, &schedule[15]);
    inverse_permutation(s0, s1, out);
}

fn key_schedule(key: &[u8], mode: Mode) -> Schedule {
    let mut schedule = [[0u8; 6]; 16];
    let (mut c, mut d) = (0u32, 0u32);
    for i in 0..28 {
        c |= bitnum(key, KEY_PERM_C[i], 31 - i as u32);
        d |= bitnum(key, KEY_PERM_D[i], 31 - i as u32);
    }
    for (i, &sh) in KEY_RND_SHIFT.iter().enumerate() {
        c = ((c << sh) | (c >> (28 - sh))) & 0xFFFF_FFF0;
        d = ((d << sh) | (d >> (28 - sh))) & 0xFFFF_FFF0;
        let togen = if mode == Mode::Decrypt { 15 - i } else { i };
        for j in 0..24 {
            schedule[togen][j / 8] |= bitnum_intr(c, KEY_COMPRESSION[j], 7 - (j % 8) as u32) as u8;
        }
        for j in 24..48 {
            schedule[togen][j / 8] |= bitnum_intr(d, KEY_COMPRESSION[j] - 27, 7 - (j % 8) as u32) as u8;
        }
    }
    schedule
}

fn tripledes_decrypt_schedule(key: &[u8; 24]) -> [Schedule; 3] {
    [
        key_schedule(&key[16..24], Mode::Decrypt),
        key_schedule(&key[8..16], Mode::Encrypt),
        key_schedule(&key[0..8], Mode::Decrypt),
    ]
}

fn tripledes_crypt(input: &[u8], schedule: &[Schedule; 3]) -> [u8; 8] {
    let mut buf = [0u8; 8];
    let mut out = [0u8; 8];
    des_crypt(input, &schedule[0], &mut buf);
    des_crypt(&buf, &schedule[1], &mut out);
    des_crypt(&out, &schedule[2], &mut buf);
    buf
}

/// zlib inflate that tolerates a truncated tail (like Node's `Z_SYNC_FLUSH`).
fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut d = Decompress::new(true);
    let mut out = Vec::with_capacity(data.len() * 4 + 64);
    loop {
        let (in0, out0) = (d.total_in(), d.total_out());
        let status = d.decompress_vec(&data[d.total_in() as usize..], &mut out, FlushDecompress::Sync).ok()?;
        if status == Status::StreamEnd || (d.total_in() as usize >= data.len() && out.len() < out.capacity()) {
            break;
        }
        if out.len() == out.capacity() {
            out.reserve(out.capacity());
        } else if d.total_in() == in0 && d.total_out() == out0 {
            break;
        }
    }
    Some(out)
}

/// Decrypts a hex QRC payload into lyric text; returns "" when it cannot be decoded.
pub fn decode_qrc(hex_data: &str) -> String {
    if hex_data.is_empty() || !hex_data.len().is_multiple_of(2) {
        return String::new();
    }
    let Ok(mut data) = hex::decode(hex_data) else { return String::new() };
    let schedule = tripledes_decrypt_schedule(QRC_KEY);
    for chunk in data.chunks_exact_mut(8) {
        let block = tripledes_crypt(chunk, &schedule);
        chunk.copy_from_slice(&block);
    }
    inflate(&data).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}
