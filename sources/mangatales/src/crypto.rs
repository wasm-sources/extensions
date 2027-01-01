use aes::Aes256;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use sha2::{Digest, Sha256};

pub(crate) fn decrypt(data: &str) -> Result<String, SourceError> {
    let parts: Vec<&str> = data.split('|').collect();
    if parts.len() < 4 {
        return Err(SourceError::Other("invalid encrypted payload".to_owned()));
    }
    let (cipher_text, iv, secret) = (
        *parts.first().ok_or(SourceError::NotFound)?,
        *parts.get(2).ok_or(SourceError::NotFound)?,
        *parts.get(3).ok_or(SourceError::NotFound)?,
    );
    let key = Sha256::digest(secret.as_bytes());
    let iv = STANDARD
        .decode(iv.as_bytes())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut bytes = STANDARD
        .decode(cipher_text.as_bytes())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let decoded = cipher
        .decrypt_padded::<Pkcs7>(&mut bytes)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    String::from_utf8(decoded.to_vec()).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use cbc::cipher::BlockModeEncrypt;

    use super::*;

    #[test]
    fn decrypt_reverses_aes_cbc_with_a_sha256_key() {
        let secret = "site-secret";
        let key = Sha256::digest(secret.as_bytes());
        let iv = [7_u8; 16];
        let plaintext = "{\"ok\":true}";
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).unwrap();
        let mut buffer = vec![0_u8; plaintext.len() + 16];
        buffer
            .get_mut(..plaintext.len())
            .unwrap()
            .copy_from_slice(plaintext.as_bytes());
        let encrypted = cipher
            .encrypt_padded::<Pkcs7>(&mut buffer, plaintext.len())
            .unwrap()
            .to_vec();
        let payload = format!(
            "{}|{}|{}|{}",
            STANDARD.encode(encrypted),
            "x",
            STANDARD.encode(iv),
            secret
        );
        assert_eq!(decrypt(&payload).unwrap(), plaintext);
    }

    #[test]
    fn decrypt_rejects_a_payload_without_four_parts() {
        assert!(decrypt("only|three").is_err());
    }
}
