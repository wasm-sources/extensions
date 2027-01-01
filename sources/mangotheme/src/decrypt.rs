use aes::Aes256;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use sha2::{Digest, Sha256};

const SALT: &str = "salt";

pub(crate) fn decrypt(payload: &str, key_string: &str) -> Result<String, SourceError> {
    let trimmed = payload.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return Ok(trimmed.to_owned());
    }

    let (iv_hex, cipher_hex) = trimmed
        .split_once(':')
        .ok_or_else(|| SourceError::Other("Invalid encrypted payload".to_owned()))?;

    let mut hasher = Sha256::new();
    hasher.update(key_string.as_bytes());
    hasher.update(SALT.as_bytes());
    let key = hasher.finalize();

    let iv = decode_hex(iv_hex)?;
    let mut ciphertext = decode_hex(cipher_hex)?;

    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
        .map_err(|error| SourceError::Other(format!("invalid cipher key or iv: {error}")))?;

    let plaintext = cipher
        .decrypt_padded::<Pkcs7>(&mut ciphertext)
        .map_err(|error| SourceError::Other(format!("decryption failed: {error}")))?;

    String::from_utf8(plaintext.to_vec())
        .map_err(|error| SourceError::Other(format!("decrypted payload is not UTF-8: {error}")))
}

fn decode_hex(input: &str) -> Result<Vec<u8>, SourceError> {
    if !input.len().is_multiple_of(2) {
        return Err(SourceError::Other("Invalid hex string length".to_owned()));
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, SourceError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(SourceError::Other(format!("Invalid hex character: {byte}"))),
    }
}

#[cfg(test)]
mod tests {
    use cbc::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};

    use super::*;

    fn encode_hex(bytes: &[u8]) -> String {
        use std::fmt::Write;
        bytes.iter().fold(String::new(), |mut out, byte| {
            let _formatted = write!(out, "{byte:02x}");
            out
        })
    }

    #[test]
    fn plaintext_json_passes_through() {
        assert_eq!(decrypt("  {\"ok\":true}  ", "k").unwrap(), "{\"ok\":true}");
        assert_eq!(decrypt("[1,2]", "k").unwrap(), "[1,2]");
    }

    #[test]
    fn decrypts_aes_256_cbc_payload() {
        let key_str = "mangotoons_encryption_key_2025";
        let mut hasher = Sha256::new();
        hasher.update(key_str.as_bytes());
        hasher.update(SALT.as_bytes());
        let key = hasher.finalize();
        let iv = [0x11_u8; 16];
        let plain = b"{\"sucesso\":true,\"dados\":[1,2,3]}";
        let mut buf = vec![0_u8; plain.len() + 16];
        buf.get_mut(..plain.len()).unwrap().copy_from_slice(plain);
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).unwrap();
        let encrypted = cipher
            .encrypt_padded::<Pkcs7>(&mut buf, plain.len())
            .unwrap();
        let payload = format!("{}:{}", encode_hex(&iv), encode_hex(encrypted));

        assert_eq!(
            decrypt(&payload, key_str).unwrap(),
            "{\"sucesso\":true,\"dados\":[1,2,3]}"
        );
    }

    #[test]
    fn rejects_malformed_payloads() {
        assert!(decrypt("not-valid", "k").is_err());
        assert!(decrypt("abc:def", "k").is_err());
    }
}
