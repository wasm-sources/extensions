use aes::Aes256;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;

use crate::dto::EncryptedEnvelopeDto;

const IV_LEN: usize = 16;
const KEY_LEN: usize = 32;
const FAILED: &str = "Failed to decrypt API response";

pub(crate) fn unwrap_body(body: &str) -> Result<String, SourceError> {
    if !(body.contains("\"encrypted\":true") || body.contains("\"encrypted\": true")) {
        return Ok(body.to_owned());
    }
    let envelope: EncryptedEnvelopeDto =
        serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))?;
    decrypt(&envelope.data, envelope.time)
}

fn decrypt(encrypted: &str, time: f64) -> Result<String, SourceError> {
    let failed = || SourceError::Other(FAILED.to_owned());
    let key = key_material(time);
    let raw = STANDARD.decode(encrypted).map_err(|_error| failed())?;
    if raw.len() < IV_LEN {
        return Err(failed());
    }
    let (iv, ciphertext) = raw.split_at(IV_LEN);
    let mut data = ciphertext.to_vec();
    let cipher =
        cbc::Decryptor::<Aes256>::new_from_slices(key.as_bytes(), iv).map_err(|_error| failed())?;
    let plain = cipher
        .decrypt_padded::<Pkcs7>(&mut data)
        .map_err(|_error| failed())?;
    Ok(String::from_utf8_lossy(plain).into_owned())
}

fn key_material(time: f64) -> String {
    let mut key = format!("{:.8}", time / 32.0);
    let padding = KEY_LEN.saturating_sub(key.len());
    key.extend(std::iter::repeat_n('0', padding));
    key.truncate(KEY_LEN);
    key
}
