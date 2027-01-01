use aes::{Aes128, Aes192, Aes256};
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use sha2::{Digest, Sha512};

pub(crate) fn decode_hex(hex: &str) -> Result<Vec<u8>, SourceError> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(SourceError::Other(format!("odd-length hex string: {hex}")));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for &pair in bytes.as_chunks::<2>().0 {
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
        other => Err(SourceError::Other(format!(
            "invalid hex digit: {}",
            char::from(other)
        ))),
    }
}

pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>, SourceError> {
    let cleaned: String = input
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    STANDARD
        .decode(cleaned)
        .map_err(|error| SourceError::Other(format!("base64 decode failed: {error}")))
}

fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; 64] {
    const BLOCK_SIZE: usize = 128;
    let mut padded_key = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha512::digest(key);
        padded_key[..64].copy_from_slice(&digest);
    } else {
        for (dest, &byte) in padded_key.iter_mut().zip(key) {
            *dest = byte;
        }
    }

    let mut inner = Sha512::new();
    let mut ipad = [0x36u8; BLOCK_SIZE];
    for (dst, src) in ipad.iter_mut().zip(padded_key.iter()) {
        *dst ^= *src;
    }
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha512::new();
    let mut opad = [0x5Cu8; BLOCK_SIZE];
    for (dst, src) in opad.iter_mut().zip(padded_key.iter()) {
        *dst ^= *src;
    }
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

pub(crate) fn pbkdf2_hmac_sha512(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    key_len: usize,
) -> Vec<u8> {
    let mut output = Vec::with_capacity(key_len);
    let mut block_index: u32 = 1;
    while output.len() < key_len {
        let mut salt_block = Vec::with_capacity(salt.len() + 4);
        salt_block.extend_from_slice(salt);
        salt_block.extend_from_slice(&block_index.to_be_bytes());

        let mut u = hmac_sha512(password, &salt_block);
        let mut t = u;
        for _ in 1..iterations {
            u = hmac_sha512(password, &u);
            for (dst, src) in t.iter_mut().zip(u.iter()) {
                *dst ^= *src;
            }
        }
        let take = (key_len - output.len()).min(t.len());
        output.extend(t.iter().take(take));
        block_index = block_index.wrapping_add(1);
    }
    output
}

pub(crate) fn passphrase_key(
    decryption_key_b64: &str,
    salt_hex: &str,
) -> Result<Vec<u8>, SourceError> {
    let passphrase = decode_base64(decryption_key_b64)?;
    let salt = decode_hex(salt_hex)?;
    Ok(pbkdf2_hmac_sha512(&passphrase, &salt, 999, 32))
}

pub(crate) fn aes_cbc_decrypt(
    key: &[u8],
    iv: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, SourceError> {
    let mut buf = ciphertext.to_vec();
    let decrypted = match key.len() {
        16 => cbc::Decryptor::<Aes128>::new_from_slices(key, iv)
            .map_err(|error| SourceError::Other(format!("aes-128 init failed: {error}")))?
            .decrypt_padded::<Pkcs7>(&mut buf)
            .map_err(|error| SourceError::Other(format!("aes-128 decrypt failed: {error}")))?,
        24 => cbc::Decryptor::<Aes192>::new_from_slices(key, iv)
            .map_err(|error| SourceError::Other(format!("aes-192 init failed: {error}")))?
            .decrypt_padded::<Pkcs7>(&mut buf)
            .map_err(|error| SourceError::Other(format!("aes-192 decrypt failed: {error}")))?,
        32 => cbc::Decryptor::<Aes256>::new_from_slices(key, iv)
            .map_err(|error| SourceError::Other(format!("aes-256 init failed: {error}")))?
            .decrypt_padded::<Pkcs7>(&mut buf)
            .map_err(|error| SourceError::Other(format!("aes-256 decrypt failed: {error}")))?,
        len => {
            return Err(SourceError::Other(format!(
                "unsupported AES key length: {len}"
            )));
        }
    };
    Ok(decrypted.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_decoding_handles_upper_and_lower_case() {
        assert_eq!(decode_hex("0a1Bff").unwrap(), vec![0x0A, 0x1B, 0xFF]);
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
    }

    #[test]
    fn pbkdf2_hmac_sha512_matches_known_vector() {
        let dk = pbkdf2_hmac_sha512(b"password", b"salt", 1, 32);
        let expected =
            decode_hex("867f70cf1ade02cff3752599a3a53dc4af34c7a669815ae5d513554e1c8cf252").unwrap();
        assert_eq!(dk, expected);
    }

    #[test]
    fn aes_256_cbc_decrypts_known_block() {
        use cbc::cipher::BlockModeEncrypt;

        let key = [0x42u8; 32];
        let iv = [0x24u8; 16];
        let mut buf = [0u8; 32];
        buf[..5].copy_from_slice(b"hello");
        let ct = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv)
            .unwrap()
            .encrypt_padded::<Pkcs7>(&mut buf, 5)
            .unwrap()
            .to_vec();
        let pt = aes_cbc_decrypt(&key, &iv, &ct).unwrap();
        assert_eq!(pt, b"hello");
    }
}
