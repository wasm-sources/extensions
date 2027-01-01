use aes::Aes128;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;

pub(crate) fn decode_hex(hex: &str) -> Result<Vec<u8>, SourceError> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(SourceError::Other(format!("Unexpected hex string: {hex}")));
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
            "Unexpected hex digit: {}",
            char::from(other)
        ))),
    }
}

pub(crate) fn aes_cbc_decrypt(
    key: &[u8],
    iv: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, SourceError> {
    let mut buf = ciphertext.to_vec();
    let plain = cbc::Decryptor::<Aes128>::new_from_slices(key, iv)
        .map_err(|error| SourceError::Other(format!("aes init failed: {error}")))?
        .decrypt_padded::<Pkcs7>(&mut buf)
        .map_err(|error| SourceError::Other(format!("aes decrypt failed: {error}")))?;
    Ok(plain.to_vec())
}

#[cfg(test)]
mod tests {
    use cbc::cipher::BlockModeEncrypt;

    use super::*;

    #[test]
    fn decodes_hex_or_reports_the_bad_digit() {
        assert_eq!(decode_hex("0a1Bff").unwrap(), vec![0x0A, 0x1B, 0xFF]);
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
    }

    #[test]
    fn decrypts_a_pkcs7_padded_block() {
        let key = *b"0p0zzpvv.nmn.oop";
        let iv = *b"dyTj4gYrEpABvHCX";
        let mut buf = [0u8; 32];
        buf[..5].copy_from_slice(b"hello");
        let ciphertext = cbc::Encryptor::<Aes128>::new_from_slices(&key, &iv)
            .unwrap()
            .encrypt_padded::<Pkcs7>(&mut buf, 5)
            .unwrap()
            .to_vec();
        assert_eq!(aes_cbc_decrypt(&key, &iv, &ciphertext).unwrap(), b"hello");
    }
}
