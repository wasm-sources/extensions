use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ext_common::api::SourceError;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::dto::SealedPagesDto;

const SIGN_KEY: &str = "85cedf4fed3602c3a35c18010b502584dee9594708ba673052d562c7f2b1a9de";
const SEAL_KEY: &str = "10dd8dff9911000f9286d3dfd8b9f72b3f763c2f783f89f5c384cff4a11988ac";
const SALT_LEN: usize = 16;
const IV_LEN: usize = 12;

fn failure(error: impl std::fmt::Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn decode_hex(raw: &str) -> Vec<u8> {
    raw.as_bytes()
        .chunks(2)
        .filter_map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        })
        .collect()
}

pub(crate) fn signature(path: &str, time: i64) -> Result<String, SourceError> {
    let mut mac = <Hmac<Sha256> as hmac::digest::KeyInit>::new_from_slice(&decode_hex(SIGN_KEY))
        .map_err(failure)?;
    mac.update(format!("{path} {time}").as_bytes());
    Ok(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

pub(crate) fn unseal(sealed: &str) -> Result<Vec<String>, SourceError> {
    let data = URL_SAFE_NO_PAD
        .decode(sealed.trim_end_matches('='))
        .map_err(failure)?;
    let (salt, rest) = data
        .split_at_checked(SALT_LEN)
        .ok_or_else(|| failure("sealed pages are too short"))?;
    let (iv, cipher) = rest
        .split_at_checked(IV_LEN)
        .ok_or_else(|| failure("sealed pages are too short"))?;
    let mut material = decode_hex(SEAL_KEY);
    material.extend_from_slice(salt);
    let key = Sha256::digest(&material);
    let cipher_key = Aes256Gcm::new_from_slice(&key).map_err(failure)?;
    let plain = cipher_key
        .decrypt(Nonce::from_slice(iv), cipher)
        .map_err(failure)?;
    let pages: SealedPagesDto = serde_json::from_slice(&plain).map_err(failure)?;
    Ok(pages.p)
}
