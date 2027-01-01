use aes::Aes256;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use md5::{Digest, Md5};

const SALTED_HEADER: &[u8] = b"Salted__";
const SALT_SIZE: usize = 8;
const KEY_SIZE: usize = 32;
const IV_SIZE: usize = 16;

pub(crate) fn crypto_js_decrypt(payload: &str, passphrase: &str) -> Result<String, SourceError> {
    let encoded: String = payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let data = STANDARD
        .decode(encoded)
        .map_err(|error| SourceError::Other(format!("base64: {error}")))?;
    if data.len() < SALT_SIZE + SALTED_HEADER.len() || !data.starts_with(SALTED_HEADER) {
        return Err(SourceError::Other("Missing Salted__ header".to_owned()));
    }
    let salt = data
        .get(SALTED_HEADER.len()..SALT_SIZE + SALTED_HEADER.len())
        .ok_or_else(|| SourceError::Other("invalid data index".to_owned()))?;
    let (key, iv) = evp_bytes_to_key(passphrase.as_bytes(), salt);
    let mut ciphertext = data
        .get(SALT_SIZE + SALTED_HEADER.len()..)
        .ok_or_else(|| SourceError::Other("invalid data index".to_owned()))?
        .to_vec();
    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
        .map_err(|error| SourceError::Other(format!("aes key/iv: {error}")))?;
    let plain = cipher
        .decrypt_padded::<Pkcs7>(&mut ciphertext)
        .map_err(|error| SourceError::Other(format!("aes padding: {error}")))?;
    String::from_utf8(plain.to_vec()).map_err(|error| SourceError::Other(format!("utf-8: {error}")))
}

fn evp_bytes_to_key(password: &[u8], salt: &[u8]) -> ([u8; KEY_SIZE], [u8; IV_SIZE]) {
    let mut derived = Vec::new();
    let mut block: Vec<u8> = Vec::new();
    while derived.len() < KEY_SIZE + IV_SIZE {
        let mut digest = Md5::new();
        digest.update(&block);
        digest.update(password);
        digest.update(salt);
        block = digest.finalize().to_vec();
        derived.extend_from_slice(&block);
    }
    let mut key = [0; KEY_SIZE];
    let mut iv = [0; IV_SIZE];
    for (dest, byte) in key.iter_mut().chain(&mut iv).zip(derived) {
        *dest = byte;
    }
    (key, iv)
}

#[cfg(test)]
mod tests {
    use cbc::cipher::{BlockModeEncrypt, block_padding::Pkcs7};

    use super::*;

    fn encrypt(plain: &str, passphrase: &str, salt: [u8; SALT_SIZE]) -> String {
        let (key, iv) = evp_bytes_to_key(passphrase.as_bytes(), &salt);
        let mut buffer = vec![0_u8; plain.len() + 16];
        buffer
            .get_mut(..plain.len())
            .unwrap()
            .copy_from_slice(plain.as_bytes());
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).unwrap();
        let mut payload = SALTED_HEADER.to_vec();
        payload.extend_from_slice(&salt);
        payload.extend_from_slice(
            cipher
                .encrypt_padded::<Pkcs7>(&mut buffer, plain.len())
                .unwrap(),
        );
        STANDARD.encode(payload)
    }

    #[test]
    fn decrypts_a_salted_payload() {
        let salt = [1, 2, 3, 4, 5, 6, 7, 8];
        let encrypted = encrypt(r#"{"pageItem":[]}"#, "AeyTest", salt);
        assert_eq!(
            crypto_js_decrypt(&encrypted, "AeyTest").unwrap(),
            r#"{"pageItem":[]}"#
        );
    }

    #[test]
    fn ignores_whitespace_around_the_base64() {
        let salt = [9, 8, 7, 6, 5, 4, 3, 2];
        let encrypted = encrypt("plain text", "secret", salt);
        let wrapped = format!("\n{encrypted}\r\n");
        assert_eq!(crypto_js_decrypt(&wrapped, "secret").unwrap(), "plain text");
    }

    #[test]
    fn rejects_a_payload_without_the_salted_header() {
        let payload = STANDARD.encode([0_u8; 24]);
        assert!(crypto_js_decrypt(&payload, "AeyTest").is_err());
    }

    #[test]
    fn derives_the_openssl_key_and_iv() {
        let (key, iv) = evp_bytes_to_key(b"password", &[0x01, 0x02]);
        assert_eq!(&key[..4], &[0x69, 0xb9, 0xcb, 0x08]);
        assert_eq!(&iv[..4], &[0x46, 0xc1, 0x57, 0x1d]);
    }
}
