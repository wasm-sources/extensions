use aes::{Aes128, Aes192, Aes256};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use ext_common::api::SourceError;

pub(crate) fn decrypt(
    hex_key: &str,
    hex_iv: &str,
    ciphertext: &[u8],
) -> Result<Vec<u8>, SourceError> {
    let key = decode_hex(hex_key)?;
    let iv: [u8; 16] = decode_hex(hex_iv)?
        .try_into()
        .map_err(|_error| SourceError::Other("bad image IV".to_owned()))?;
    let mut buffer = ciphertext.to_vec();
    match key.len() {
        16 => run::<cbc::Decryptor<Aes128>>(&key, &iv, &mut buffer),
        24 => run::<cbc::Decryptor<Aes192>>(&key, &iv, &mut buffer),
        32 => run::<cbc::Decryptor<Aes256>>(&key, &iv, &mut buffer),
        _ => Err(SourceError::Other("bad image key length".to_owned())),
    }
}

fn run<C>(key: &[u8], iv: &[u8; 16], buffer: &mut [u8]) -> Result<Vec<u8>, SourceError>
where
    C: BlockDecryptMut + KeyIvInit,
{
    let decryptor = C::new_from_slices(key, iv)
        .map_err(|_error| SourceError::Other("bad cipher key".to_owned()))?;
    let plain = decryptor
        .decrypt_padded_mut::<Pkcs7>(buffer)
        .map_err(|_error| SourceError::Other("could not decrypt the image".to_owned()))?;
    Ok(plain.to_vec())
}

fn decode_hex(value: &str) -> Result<Vec<u8>, SourceError> {
    if !value.len().is_multiple_of(2) {
        return Err(SourceError::Other("bad hex string".to_owned()));
    }
    value
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let text =
                std::str::from_utf8(pair).map_err(|error| SourceError::Other(error.to_string()))?;
            u8::from_str_radix(text, 16)
                .map_err(|_error| SourceError::Other("bad hex string".to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_a_hex_keyed_aes128_image() {
        let plain = decrypt(
            "0102030405060708090a0b0c0d0e0f10",
            "00112233445566778899aabbccddeeff",
            &hex("a8aced70c21a4774d6da5a429d55957a963ec1a4b230d878b9478dae781a109e"),
        )
        .expect("decrypt");
        assert_eq!(plain, b"\xff\xd8\xff\xe0fake-jpeg-body");
    }

    #[test]
    fn decrypts_a_hex_keyed_aes256_image() {
        let plain = decrypt(
            "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20",
            "00112233445566778899aabbccddeeff",
            &hex("383a2268e890924a326bda818b7f024742128e89bfdcffb19c99b5f2c9734bfb"),
        )
        .expect("decrypt");
        assert_eq!(plain, b"\xff\xd8\xff\xe0fake-jpeg-body");
    }

    #[test]
    fn rejects_a_short_iv() {
        assert!(decrypt("0102", "00", b"x").is_err());
    }

    fn hex(value: &str) -> Vec<u8> {
        decode_hex(value).expect("hex")
    }
}
