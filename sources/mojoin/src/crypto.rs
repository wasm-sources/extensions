use aes::{Aes128, Aes256};
use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use sha2::{Digest, Sha512};

const SEED: &[u8] = b"freereadingcomicstar";
const BASE64_LENIENT: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

fn decode_mime_base64(input: &[u8]) -> Result<Vec<u8>, SourceError> {
    let cleaned: Vec<u8> = input
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    BASE64_LENIENT
        .decode(cleaned)
        .map_err(|error| SourceError::Other(format!("base64 decode failed: {error}")))
}

fn decode_hex(input: &str) -> Result<Vec<u8>, SourceError> {
    let (pairs, rem) = input.as_bytes().as_chunks::<2>();
    if !rem.is_empty() {
        return Err(SourceError::Other("invalid hex length".to_owned()));
    }
    let mut out = Vec::with_capacity(pairs.len());
    for &[hi, lo] in pairs {
        let high = hex_nibble(hi)?;
        let low = hex_nibble(lo)?;
        out.push((high << 4) | low);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, SourceError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(SourceError::Other("invalid hex digit".to_owned())),
    }
}

fn aes_cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, SourceError> {
    let mut buf = data.to_vec();
    match key.len() {
        16 => cbc::Decryptor::<Aes128>::new_from_slices(key, iv)
            .map_err(|error| SourceError::Other(error.to_string()))?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map(<[u8]>::to_vec)
            .map_err(|error| SourceError::Other(error.to_string())),
        32 => cbc::Decryptor::<Aes256>::new_from_slices(key, iv)
            .map_err(|error| SourceError::Other(error.to_string()))?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map(<[u8]>::to_vec)
            .map_err(|error| SourceError::Other(error.to_string())),
        len => Err(SourceError::Other(format!(
            "unsupported AES key size {len}"
        ))),
    }
}

pub(crate) fn decrypt_key_iv(image_key: &str) -> Result<(Vec<u8>, Vec<u8>), SourceError> {
    let hash = Sha512::digest(SEED);
    let encrypted = decode_mime_base64(image_key.as_bytes())?;
    let key = hash
        .get(..32)
        .ok_or_else(|| SourceError::Other("invalid hash key".to_owned()))?;
    let iv = hash
        .get(15..31)
        .ok_or_else(|| SourceError::Other("invalid hash iv".to_owned()))?;
    let decrypted = aes_cbc_decrypt(key, iv, &encrypted)?;
    let pair =
        String::from_utf8(decrypted).map_err(|error| SourceError::Other(error.to_string()))?;
    let (key_hex, iv_hex) = pair
        .split_once(':')
        .ok_or_else(|| SourceError::Other("malformed image key".to_owned()))?;
    Ok((decode_hex(key_hex)?, decode_hex(iv_hex)?))
}

pub(crate) fn decrypt_image(image_key: &str, body: &[u8]) -> Result<Vec<u8>, SourceError> {
    let (key, iv) = decrypt_key_iv(image_key)?;
    let data_uri = aes_cbc_decrypt(&key, &iv, body)?;
    let comma = data_uri
        .iter()
        .position(|&byte| byte == b',')
        .ok_or_else(|| SourceError::Other("missing data URI comma".to_owned()))?;
    let payload = data_uri
        .get(comma + 1..)
        .ok_or_else(|| SourceError::Other("empty data URI payload".to_owned()))?;
    decode_mime_base64(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_recorded_image_key() {
        let recorded = "LM1U3dMnlCmlb/EJ7sEJjXDIDAkdlGx5ZsnKkaz+MUHF1NbsRMeLZ2mkIF5fQlzruPCi9poPgz+OAIj20rkyUMS3DctCEc2cvFo/7TGw3gyLWPw+angEU1se/U7uYZZjeNrnMEV57wJNP66CeZBiNA==";
        let (key, iv) = decrypt_key_iv(recorded).expect("decrypt key");
        assert!(key.len() == 16 || key.len() == 32);
        assert_eq!(iv.len(), 16);
    }
}
