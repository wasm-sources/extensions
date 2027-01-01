use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::read::GzDecoder;
use std::io::Read;

const ENCRYPTION_KEY: &str = "super_secret_key_for_manga_app_1";
const IV_SIZE: usize = 12;

fn normalized_key() -> [u8; 32] {
    let mut key = [b'0'; 32];
    let bytes = ENCRYPTION_KEY.as_bytes();
    let length = bytes.len().min(32);
    for (dest, &byte) in key.iter_mut().zip(bytes).take(length) {
        *dest = byte;
    }
    key
}

pub(crate) fn decrypt_payload(payload: &str) -> Option<String> {
    let combined = STANDARD.decode(payload).ok()?;
    let (iv, encrypted) = combined.split_at_checked(IV_SIZE)?;
    if encrypted.is_empty() {
        return None;
    }
    let cipher = Aes256Gcm::new_from_slice(&normalized_key()).ok()?;
    let compressed = cipher.decrypt(Nonce::from_slice(iv), encrypted).ok()?;
    let mut decoded = String::new();
    GzDecoder::new(compressed.as_slice())
        .read_to_string(&mut decoded)
        .ok()?;
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_the_key_to_32_bytes() {
        assert_eq!(normalized_key().len(), 32);
        assert!(normalized_key().starts_with(b"super_secret_key_for_manga_app_1"));
    }

    #[test]
    fn rejects_short_and_invalid_payloads() {
        assert_eq!(decrypt_payload(""), None);
        assert_eq!(decrypt_payload("AAAA"), None);
        assert_eq!(decrypt_payload("not base64 at all!!"), None);
    }
}
