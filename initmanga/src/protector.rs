use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImage, GenericImageView, RgbaImage};

use crate::crypto::decode_base64;

const STRIPS: usize = 16;

struct XorShift32(i32);

impl XorShift32 {
    fn next(&mut self) -> i32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= (x.cast_unsigned() >> 17).cast_signed();
        x ^= x << 5;
        self.0 = x;
        x
    }

    fn next_byte(&mut self) -> u8 {
        (self.next().cast_unsigned() & 0xFF) as u8
    }
}

fn hash(text: &str, length: i32) -> i32 {
    let mut h: i32 = 5381;
    for unit in text.encode_utf16() {
        h = h.wrapping_mul(33).wrapping_add(i32::from(unit));
    }
    let result = h.wrapping_mul(33).wrapping_add(length & 0xFFFF);
    if result == 0 { 1 } else { result }
}

pub fn proof(token: &str, chapter_id: &str) -> Result<String, SourceError> {
    let cid: i32 = chapter_id
        .parse()
        .map_err(|error| SourceError::Other(format!("invalid chapter id {chapter_id}: {error}")))?;
    let value = hash(&format!("{token}:{chapter_id}:imip_v24"), cid).cast_unsigned();
    Ok(value.to_string())
}

pub fn unlock(
    masked_key_b64: &str,
    salt: Option<&str>,
    masked_urls_b64: &str,
    token: &str,
    chapter_id: &str,
) -> Result<(String, Vec<String>), SourceError> {
    let seed = match salt {
        Some(value) if !value.is_empty() => format!("{token}_{chapter_id}_{value}"),
        _ => format!("{token}_{chapter_id}"),
    };
    let mut rng = XorShift32(hash(&seed, 32));
    let masked_key = decode_base64(masked_key_b64)?;
    if masked_key.len() < 32 {
        return Err(SourceError::Other(
            "masked image key shorter than 32 bytes".to_owned(),
        ));
    }
    let mut key_bytes = [0u8; 32];
    let mut key = String::with_capacity(32);
    for (slot, &byte) in key_bytes.iter_mut().zip(masked_key.iter().take(32)) {
        let plain = byte ^ rng.next_byte();
        *slot = plain;
        key.push(char::from(plain));
    }
    let masked_urls = decode_base64(masked_urls_b64)?;
    let url_bytes: Vec<u8> = masked_urls
        .iter()
        .enumerate()
        .map(|(i, &byte)| byte ^ rng.next_byte() ^ key_bytes[i % 32])
        .collect();
    let urls: Vec<String> = serde_json::from_slice(&url_bytes)
        .map_err(|error| SourceError::Other(format!("failed to parse unlocked urls: {error}")))?;
    Ok((key, urls))
}

pub fn decrypt(data: &[u8], key: &str) -> Result<(Vec<u8>, Option<&'static str>), SourceError> {
    let len = data.len();
    if len < 68 || data[len - 3] != 0x38 || data[len - 2] != 0x7E {
        return Err(SourceError::Other("Failed to decrypt image".to_owned()));
    }
    let shuffled = match data[len - 1] {
        0x91 => false,
        0x92 => true,
        _ => return Err(SourceError::Other("Failed to decrypt image".to_owned())),
    };
    let key_units: Vec<u16> = key.encode_utf16().collect();
    if key_units.is_empty() {
        return Err(SourceError::Other("Failed to decrypt image".to_owned()));
    }

    let total_len = len - 36;
    let scramble_len = 1024.min(total_len - 32);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "hash uses low 16 bits of total_len matching Kotlin totalLen.toInt()"
    )]
    let mut rng = XorShift32(hash(key, total_len as i32));
    let body_mask: Vec<u8> = (0..scramble_len).map(|_| rng.next_byte()).collect();
    let header_mask: [u8; 32] = std::array::from_fn(|_| rng.next_byte());

    let mut checksum: u8 = 0x5A;
    let mut header = [0u8; 32];
    for i in 0..32 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "XOR with key char code low byte matching Kotlin"
        )]
        let key_byte = key_units[(i * 13 + 3) % key_units.len()] as u8;
        let byte = data[total_len + i] ^ key_byte ^ header_mask[i];
        checksum ^= byte;
        header[i] = byte;
    }
    if (data[len - 4] ^ 0xA5) != checksum {
        return Err(SourceError::Other("Failed to decrypt image".to_owned()));
    }

    let mut image = Vec::with_capacity(total_len);
    image.extend_from_slice(&header);
    for (i, &enc) in data[32..32 + scramble_len].iter().enumerate() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "XOR with key char code low byte matching Kotlin"
        )]
        let key_byte = key_units[(i * 7 + 11) % key_units.len()] as u8;
        let byte = enc ^ key_byte ^ body_mask[i];
        image.push(byte.rotate_left(4));
    }
    image.extend_from_slice(&data[32 + scramble_len..total_len]);

    if !shuffled {
        return Ok((image, None));
    }

    let decoded = image::load_from_memory(&image)
        .map_err(|error| SourceError::Other(format!("failed to decode protected image: {error}")))?
        .to_rgba8();
    let (width, height) = decoded.dimensions();
    let strip_height = (height / 16 / 8) * 8;
    if width < 64 || strip_height < 16 {
        return Ok((image, None));
    }
    let unshuffled = unshuffle(&decoded, strip_height, key)?;
    let mut out = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut out, 90)
        .encode_image(&unshuffled)
        .map_err(|error| SourceError::Other(format!("failed to encode jpeg: {error}")))?;
    Ok((out.into_inner(), Some("image/jpeg")))
}

fn unshuffle(image: &RgbaImage, strip_height: u32, key: &str) -> Result<RgbaImage, SourceError> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "STRIPS is 16"
    )]
    let mut rng = XorShift32(hash(&format!("{key}_imip_s25"), STRIPS as i32));
    let mut strips: [usize; STRIPS] = std::array::from_fn(|i| i);
    for i in (1..STRIPS).rev() {
        let j = (rng.next().cast_unsigned() & 0x7FFF_FFFF) as usize % (i + 1);
        strips.swap(i, j);
    }
    let width = image.width();
    let mut result = image.clone();
    for (slot, strip) in strips.into_iter().enumerate() {
        let slot_y = u32::try_from(slot).unwrap_or(0) * strip_height;
        let strip_y = u32::try_from(strip).unwrap_or(0) * strip_height;
        let view = image.view(0, slot_y, width, strip_height);
        result
            .copy_from(&*view, 0, strip_y)
            .map_err(|error| SourceError::Other(format!("strip copy failed: {error}")))?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::STANDARD};

    use super::*;

    #[test]
    fn proof_is_deterministic_unsigned_decimal() {
        let value = proof("tok123", "42").unwrap();
        assert!(value.parse::<u32>().is_ok());
        assert_eq!(value, proof("tok123", "42").unwrap());
    }

    #[test]
    fn unlock_round_trips_key_and_urls() {
        let token = "abc";
        let cid = "99";
        let salt = "xyz";
        let plain_key = "0123456789abcdef0123456789abcdef";
        let urls_json = r#"["https://example.com/1.webp","https://example.com/2.webp"]"#;

        let mut rng = XorShift32(hash("abc_99_xyz", 32));
        let masked_key: Vec<u8> = plain_key.bytes().map(|b| b ^ rng.next_byte()).collect();
        let masked_urls: Vec<u8> = urls_json
            .bytes()
            .enumerate()
            .map(|(i, b)| b ^ rng.next_byte() ^ plain_key.as_bytes()[i % 32])
            .collect();

        let (key, urls) = unlock(
            &STANDARD.encode(masked_key),
            Some(salt),
            &STANDARD.encode(masked_urls),
            token,
            cid,
        )
        .unwrap();
        assert_eq!(key, plain_key);
        assert_eq!(
            urls,
            vec!["https://example.com/1.webp", "https://example.com/2.webp"]
        );
    }

    #[test]
    fn decrypt_unshuffled_round_trips_payload() {
        let key = "0123456789abcdef0123456789abcdef";
        let key_bytes = key.as_bytes();
        let plain: Vec<u8> = (0u8..120).collect();
        let total_len = plain.len();
        let scramble_len = 1024.min(total_len - 32);

        let mut rng = XorShift32(hash(key, i32::try_from(total_len).unwrap()));
        let body_mask: Vec<u8> = (0..scramble_len).map(|_| rng.next_byte()).collect();
        let header_mask: [u8; 32] = std::array::from_fn(|_| rng.next_byte());

        let mut blob = vec![0xEEu8; 32];
        for i in 0..scramble_len {
            let rotated = plain[32 + i].rotate_left(4);
            blob.push(rotated ^ key_bytes[(i * 7 + 11) % key_bytes.len()] ^ body_mask[i]);
        }
        blob.extend_from_slice(&plain[32 + scramble_len..]);

        let mut checksum = 0x5Au8;
        for i in 0..32 {
            let b = plain[i];
            checksum ^= b;
            blob.push(b ^ key_bytes[(i * 13 + 3) % key_bytes.len()] ^ header_mask[i]);
        }
        blob.push(checksum ^ 0xA5);
        blob.push(0x38);
        blob.push(0x7E);
        blob.push(0x91);

        let (decrypted, content_type) = decrypt(&blob, key).unwrap();
        assert_eq!(decrypted, plain);
        assert_eq!(content_type, None);
    }
}
