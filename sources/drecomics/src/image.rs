use aes::Aes256;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;

pub(crate) fn split_fragment(url: &str) -> (&str, Option<(&str, &str)>) {
    match url.split_once('#') {
        Some((clean, fragment)) => match fragment.split_once(':') {
            Some((key, iv)) => (clean, Some((key, iv))),
            None => (url, None),
        },
        None => (url, None),
    }
}

pub(crate) fn decrypt(data: &[u8], key_b64: &str, iv_b64: &str) -> Result<Vec<u8>, SourceError> {
    let key = STANDARD
        .decode(key_b64)
        .map_err(|error| SourceError::Other(format!("image key: {error}")))?;
    let iv = STANDARD
        .decode(iv_b64)
        .map_err(|error| SourceError::Other(format!("image iv: {error}")))?;
    let mut buffer = data.to_vec();
    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
        .map_err(|error| SourceError::Other(format!("image cipher: {error}")))?;
    let plain = cipher
        .decrypt_padded::<Pkcs7>(&mut buffer)
        .map_err(|error| SourceError::Other(format!("image padding: {error}")))?;
    Ok(plain.to_vec())
}

#[cfg(test)]
mod tests {
    use cbc::cipher::{BlockModeEncrypt, block_padding::Pkcs7};

    use super::*;

    #[test]
    fn splits_the_decryption_fragment() {
        let url = "https://cdn.example.test/a.webp.enc#a2V5:aXY=";
        assert_eq!(
            split_fragment(url),
            (
                "https://cdn.example.test/a.webp.enc",
                Some(("a2V5", "aXY="))
            )
        );
        assert_eq!(
            split_fragment("https://cdn.example.test/a.webp"),
            ("https://cdn.example.test/a.webp", None)
        );
        assert_eq!(
            split_fragment("https://cdn.example.test/a.webp#nocolon"),
            ("https://cdn.example.test/a.webp#nocolon", None)
        );
    }

    #[test]
    fn decrypts_a_pkcs7_block() {
        let key = [3_u8; 32];
        let iv = [5_u8; 16];
        let plain = b"page-bytes";
        let mut buffer = vec![0_u8; plain.len() + 16];
        buffer
            .get_mut(..plain.len())
            .unwrap()
            .copy_from_slice(plain);
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).unwrap();
        let encrypted = cipher
            .encrypt_padded::<Pkcs7>(&mut buffer, plain.len())
            .unwrap();
        let decrypted = decrypt(encrypted, &STANDARD.encode(key), &STANDARD.encode(iv)).unwrap();
        assert_eq!(decrypted, plain);
    }
}
