use aes::{Aes128, Aes256};
use cbc::Decryptor;
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;

type Aes128CbcDecryptor = Decryptor<Aes128>;
type Aes256CbcDecryptor = Decryptor<Aes256>;

pub(crate) struct Cipher<'a> {
    pub key: &'a str,
    pub iv: &'a str,
}

pub(crate) fn split_fragment(image_url: &str) -> (&str, Option<Cipher<'_>>) {
    let Some((request_url, fragment)) = image_url.split_once('#') else {
        return (image_url, None);
    };
    match fragment.split_once(':') {
        Some((key, iv)) => (request_url, Some(Cipher { key, iv })),
        None => (request_url, None),
    }
}

pub(crate) fn decrypt(body: &[u8], cipher: &Cipher<'_>) -> Result<Vec<u8>, SourceError> {
    let key = decode_hex(cipher.key)?;
    let iv = decode_hex(cipher.iv)?;
    let mut buffer = body.to_vec();
    let plain = match key.len() {
        16 => Aes128CbcDecryptor::new_from_slices(&key, &iv)
            .map_err(|_error| bad_key())?
            .decrypt_padded_mut::<Pkcs7>(&mut buffer)
            .map(<[u8]>::to_vec),
        32 => Aes256CbcDecryptor::new_from_slices(&key, &iv)
            .map_err(|_error| bad_key())?
            .decrypt_padded_mut::<Pkcs7>(&mut buffer)
            .map(<[u8]>::to_vec),
        _ => return Err(bad_key()),
    };
    plain.map_err(|_error| SourceError::Other("could not decrypt the image".to_owned()))
}

fn bad_key() -> SourceError {
    SourceError::Other("invalid image key or IV".to_owned())
}

fn decode_hex(value: &str) -> Result<Vec<u8>, SourceError> {
    if !value.len().is_multiple_of(2) {
        return Err(bad_key());
    }
    value
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|text| u8::from_str_radix(text, 16).ok())
                .ok_or_else(bad_key)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragments_carry_the_key_and_iv() {
        let (url, cipher) = split_fragment("https://img.test/p.avif.enc?h=1#abcd:0102");
        assert_eq!(url, "https://img.test/p.avif.enc?h=1");
        let cipher = cipher.expect("cipher");
        assert_eq!((cipher.key, cipher.iv), ("abcd", "0102"));
        let (plain_url, none) = split_fragment("https://img.test/p.avif");
        assert_eq!(plain_url, "https://img.test/p.avif");
        assert!(none.is_none());
    }

    #[test]
    fn hex_decodes_pairs_and_rejects_odd_lengths() {
        assert_eq!(decode_hex("00ff7A").ok(), Some(vec![0x00, 0xFF, 0x7A]));
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
    }

    #[test]
    fn decrypts_a_padded_aes_cbc_body() {
        use cbc::cipher::BlockEncryptMut;
        type Encryptor = cbc::Encryptor<Aes128>;
        let key = [7_u8; 16];
        let iv = [9_u8; 16];
        let mut buffer = [0_u8; 32];
        buffer[..5].copy_from_slice(b"image");
        let encrypted = Encryptor::new_from_slices(&key, &iv)
            .expect("key")
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, 5)
            .expect("encrypt")
            .to_vec();
        let key_hex = "07".repeat(16);
        let iv_hex = "09".repeat(16);
        let cipher = Cipher {
            key: &key_hex,
            iv: &iv_hex,
        };
        assert_eq!(decrypt(&encrypted, &cipher).expect("plain"), b"image");
    }
}
