//! NetEase request encryption, ported from LX `wy/utils/crypto.js`
//! (itself from NeteaseCloudMusicApi `util/crypto.js`).

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use lx_core::util::md5_hex;
use lx_core::{anyhow, Result};
use num_bigint::BigUint;
use rand::Rng;

type CbcEnc = cbc::Encryptor<aes::Aes128>;
type EcbEnc = ecb::Encryptor<aes::Aes128>;
type EcbDec = ecb::Decryptor<aes::Aes128>;

const IV: &[u8; 16] = b"0102030405060708";
const PRESET_KEY: &[u8; 16] = b"0CoJUm6Qyw8W8jud";
const LINUXAPI_KEY: &[u8; 16] = b"rFgB&h#%2?^eDg:Q";
const EAPI_KEY: &[u8; 16] = b"e82ckenh8dichen8";
const BASE62: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
/// Modulus of the 1024-bit public key in crypto.js (exponent 65537).
const RSA_MODULUS: &str = "e0b509f6259df8642dbc35662901477df22677ec152b5ff68ace615bb7b725152b3ab17a876aea8a5aa76d2e417629ec4ee341f56135fccf695280104e0312ecbda92557c93870114af6c9d05c4f7f0c3685b7a46bee255932575cce10b424d813cfe4875d3e82047b97ddef52741d546b8e289dc6935b3ece0462db0a22b8e7";

fn aes_cbc(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    CbcEnc::new(key.into(), IV.into()).encrypt_padded_vec_mut::<Pkcs7>(data)
}

fn aes_ecb(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    EcbEnc::new(key.into()).encrypt_padded_vec_mut::<Pkcs7>(data)
}

/// Textbook RSA (`RSA_NO_PADDING`): the message is left-padded with zeros to 128 bytes.
fn rsa_no_padding(msg: &[u8]) -> String {
    let n = BigUint::parse_bytes(RSA_MODULUS.as_bytes(), 16).expect("constant modulus");
    let c = BigUint::from_bytes_be(msg).modpow(&BigUint::from(65537u32), &n);
    let bytes = c.to_bytes_be();
    let mut out = vec![0u8; 128usize.saturating_sub(bytes.len())];
    out.extend_from_slice(&bytes);
    hex::encode(out)
}

fn weapi_with_key(text: &str, secret: &[u8; 16]) -> (String, String) {
    let first = B64.encode(aes_cbc(text.as_bytes(), PRESET_KEY));
    let params = B64.encode(aes_cbc(first.as_bytes(), secret));
    let mut reversed = *secret;
    reversed.reverse();
    (params, rsa_no_padding(&reversed))
}

/// `weapi`: returns the `params` and `encSecKey` form fields.
pub fn weapi(text: &str) -> (String, String) {
    let mut rng = rand::thread_rng();
    let mut secret = [0u8; 16];
    for b in secret.iter_mut() {
        *b = BASE62[rng.gen::<u8>() as usize % 62];
    }
    weapi_with_key(text, &secret)
}

/// `linuxapi`: returns the `eparams` form field.
#[allow(dead_code)]
pub fn linuxapi(text: &str) -> String {
    hex::encode_upper(aes_ecb(text.as_bytes(), LINUXAPI_KEY))
}

/// `eapi`: returns the `params` form field for API path `url` (e.g. `/api/song/lyric/v1`).
pub fn eapi(url: &str, text: &str) -> String {
    let digest = md5_hex(format!("nobody{url}use{text}md5forencrypt"));
    let data = format!("{url}-36cd479b6b5-{text}-36cd479b6b5-{digest}");
    hex::encode_upper(aes_ecb(data.as_bytes(), EAPI_KEY))
}

/// Decrypts an eapi response body (only sent encrypted when asked for with `e_r`).
#[allow(dead_code)]
pub fn eapi_decrypt(data: &[u8]) -> Result<String> {
    let plain = EcbDec::new(EAPI_KEY.into())
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|e| anyhow!("eapi decrypt: {e}"))?;
    Ok(String::from_utf8_lossy(&plain).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values produced by the JS reference with Node's `crypto`.
    #[test]
    fn weapi_matches_node() {
        let (params, enc) = weapi_with_key(r#"{"s":"x"}"#, b"abcdefghijklmnop");
        assert_eq!(params, "nOo18OuyV42N3QVh49UgJ8d3eJHpIj6TtxORKWkj5io=");
        assert_eq!(enc, "d15a1683c992095d0c234c19966605c5c5964911268bbeda8cb8d08d834913e59d53b32358903a121b5fca784c1f5ae44951fd02524df58ecc98e52cc7cf8689b42c2e93ddf05b0592512d87f5960467e2f086c018849d76014d323500e30f13ef4cafbb0cf5a66731a3f1776c75ca35d0062dac70a3e33245afabcf47938487");
    }

    #[test]
    fn eapi_matches_node() {
        let p = eapi("/api/x", "{\"a\":1}");
        assert_eq!(p, "D491EC3F25D615CBF708BAD78E56B202A8A37BC22E73BCE8C40DEF16F8534D0424822A318D6DDCCBBB5ADEF3A851A968C6C3355E872809B041863ADB58A139942F083527E1C5780F3FCA1B0C3BFCE696");
        let raw = hex::decode(&p).unwrap();
        let plain = eapi_decrypt(&raw).unwrap();
        assert!(plain.starts_with("/api/x-36cd479b6b5-{\"a\":1}-36cd479b6b5-"));
    }
}
