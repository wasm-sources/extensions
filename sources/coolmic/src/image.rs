use aes::Aes256;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use sha2::Sha256;

type Aes256CbcDecryptor = cbc::Decryptor<Aes256>;

const KEY_SIZE: usize = 32;
const BLOCK_SIZE: usize = 16;

pub(crate) fn decrypt_page(
    password: &str,
    salt_base64: &str,
    iv_base64: &str,
    iterations: u32,
    encrypted_base64: &str,
) -> Result<Vec<u8>, SourceError> {
    let salt = decode(salt_base64)?;
    let iv: [u8; BLOCK_SIZE] = decode(iv_base64)?
        .try_into()
        .map_err(|_error| SourceError::Other("bad image IV".to_owned()))?;
    let ciphertext = decode(encrypted_base64)?;
    let mut key = [0_u8; KEY_SIZE];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iterations, &mut key);
    let mut buffer = ciphertext;
    let plain = Aes256CbcDecryptor::new(&key.into(), &iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buffer)
        .map_err(|_error| SourceError::Other("could not decrypt the image".to_owned()))?;
    Ok(plain.to_vec())
}

fn decode(value: &str) -> Result<Vec<u8>, SourceError> {
    let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD
        .decode(compact)
        .map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_matches_the_published_hmac_sha256_vector() {
        use std::fmt::Write;

        let mut key = [0_u8; KEY_SIZE];
        pbkdf2::pbkdf2_hmac::<Sha256>(b"password", b"salt", 1, &mut key);
        let hex = key.iter().fold(String::new(), |mut out, byte| {
            let _formatted = write!(out, "{byte:02x}");
            out
        });
        assert_eq!(
            hex,
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
    }

    #[test]
    fn decrypts_an_aes_cbc_page() {
        let plain = decrypt_page(
            "secret-key",
            "c2FsdHNhbHQ=",
            "ABEiM0RVZneImaq7zN3u/w==",
            1000,
            "D50XRivuL/xJH3PbqW6IvqFNc1TYuracu3FVWdbtlPY=",
        )
        .expect("decrypt");
        assert_eq!(plain, b"coolmic image bytes");
    }

    #[test]
    fn rejects_a_wrong_block_size_iv() {
        assert!(decrypt_page("secret-key", "c2FsdHNhbHQ=", "AAEC", 1000, "AAA=").is_err());
    }
}
