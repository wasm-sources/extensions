use aes::Aes256;
use base64::Engine;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::NoPadding};
use ext_common::api::SourceError;
use sha2::{Digest, Sha256};

const TIMESTAMP_HEADER_SIZE: usize = 8;
const AES_KEY_SIZE: usize = 16;
const CHUNK4: &str = "98b8937ff9fe8aa877d0a0687b90b129940b5e8fbfebd730d62559b1f166fc76";

fn decode_base64(value: &str) -> Result<Vec<u8>, SourceError> {
    base64::engine::general_purpose::URL_SAFE
        .decode(value)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(value))
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn decode_hex(value: &str) -> Result<Vec<u8>, SourceError> {
    let bytes = value.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(SourceError::Other("odd hex length".to_owned()));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let text =
            std::str::from_utf8(pair).map_err(|error| SourceError::Other(error.to_string()))?;
        let byte =
            u8::from_str_radix(text, 16).map_err(|error| SourceError::Other(error.to_string()))?;
        out.push(byte);
    }
    Ok(out)
}

fn aes_cbc_decrypt(key: &[u8], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, SourceError> {
    let mut buffer = ciphertext.to_vec();
    cbc::Decryptor::<Aes256>::new_from_slices(key, iv)
        .map_err(|error| SourceError::Other(error.to_string()))?
        .decrypt_padded::<NoPadding>(&mut buffer)
        .map(<[u8]>::to_vec)
        .map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn resolve_image_key(token: &str) -> Result<String, SourceError> {
    let parts: Vec<&str> = token.split('.').collect();
    let material = decode_base64(parts.get(1).copied().unwrap_or_default())?;
    let origin = decode_base64(parts.get(2).copied().unwrap_or_default())?;
    let content_id = decode_base64(parts.get(3).copied().unwrap_or_default())?;
    let mut hasher = Sha256::new();
    hasher.update(material.get(..TIMESTAMP_HEADER_SIZE).unwrap_or_default());
    hasher.update(&origin);
    hasher.update(&content_id);
    hasher.update(decode_hex(CHUNK4)?);
    let master = hasher.finalize();
    let iv = [0u8; AES_KEY_SIZE];
    let unwrapped = aes_cbc_decrypt(
        &master,
        &iv,
        material.get(TIMESTAMP_HEADER_SIZE..).unwrap_or_default(),
    )?;
    let key: Vec<u8> = unwrapped
        .get(AES_KEY_SIZE..AES_KEY_SIZE * 2)
        .unwrap_or_default()
        .iter()
        .map(|byte| !byte)
        .collect();
    Ok(key.iter().fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        let _formatted = write!(hex, "{byte:02x}");
        hex
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_url_safe_base64_with_and_without_padding() {
        assert_eq!(decode_base64("YWJj").expect("plain"), b"abc");
        assert_eq!(decode_base64("YWJjZA==").expect("padded"), b"abcd");
        assert!(decode_base64("!!!").is_err());
    }

    #[test]
    fn inverts_the_unwrapped_key_bytes() {
        let key: Vec<u8> = vec![0x00, 0xff, 0x0f, 0xf0];
        let inverted: Vec<u8> = key.iter().map(|byte| !byte).collect();
        assert_eq!(inverted, vec![0xff, 0x00, 0xf0, 0x0f]);
    }

    #[test]
    fn rounds_trip_aes_cbc_without_padding() {
        use cbc::cipher::BlockModeEncrypt;
        let key = [7u8; 32];
        let iv = [0u8; 16];
        let plain: Vec<u8> = (0u8..48).collect();
        let mut buffer = plain.clone();
        let len = plain.len();
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).expect("encryptor");
        cipher
            .encrypt_padded::<NoPadding>(&mut buffer, len)
            .expect("encrypt");
        assert_eq!(aes_cbc_decrypt(&key, &iv, &buffer).expect("decrypt"), plain);
    }
}
