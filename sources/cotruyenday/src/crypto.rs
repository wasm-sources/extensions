use aes::Aes256;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;

const AES_KEY_B64: &str = "SGVsbG8gQUVTIDI1NiBTYW1wbGUgS2V5IEZvciBZb3U=";

pub(crate) fn decrypt_image_urls(iv_b64: &str, data_b64: &str) -> Result<Vec<String>, SourceError> {
    let key = STANDARD
        .decode(AES_KEY_B64)
        .map_err(|error| SourceError::Other(format!("aes key: {error}")))?;
    let iv = STANDARD
        .decode(iv_b64)
        .map_err(|error| SourceError::Other(format!("image iv: {error}")))?;
    let mut data = STANDARD
        .decode(data_b64)
        .map_err(|error| SourceError::Other(format!("image data: {error}")))?;
    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
        .map_err(|error| SourceError::Other(format!("aes cipher: {error}")))?;
    let plain = cipher
        .decrypt_padded::<Pkcs7>(&mut data)
        .map_err(|error| SourceError::Other(format!("image padding: {error}")))?;
    serde_json::from_slice(plain)
        .map_err(|error| SourceError::Other(format!("image list: {error}")))
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use cbc::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};

    use super::*;

    #[test]
    fn round_trips_a_pkcs7_encrypted_list() {
        let key = STANDARD.decode(AES_KEY_B64).unwrap();
        let iv = [7_u8; 16];
        let plain = br#"["https://example.test/1.webp","https://example.test/2.webp"]"#;
        let mut buffer = vec![0_u8; plain.len() + 16];
        buffer
            .get_mut(..plain.len())
            .unwrap()
            .copy_from_slice(plain);
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).unwrap();
        let encrypted = cipher
            .encrypt_padded::<Pkcs7>(&mut buffer, plain.len())
            .unwrap();
        let urls = decrypt_image_urls(&STANDARD.encode(iv), &STANDARD.encode(encrypted)).unwrap();
        assert_eq!(
            urls,
            vec![
                "https://example.test/1.webp".to_owned(),
                "https://example.test/2.webp".to_owned()
            ]
        );
    }

    #[test]
    fn rejects_a_bad_iv() {
        assert!(decrypt_image_urls("AAAA", "AAAA").is_err());
    }
}
