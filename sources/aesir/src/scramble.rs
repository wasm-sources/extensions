use std::io::Cursor;

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImage, GenericImageView, ImageReader, RgbaImage};
use sha2::{Digest, Sha256};

const JPEG_QUALITY: u8 = 95;

pub(crate) fn decrypt_seed(
    seed: &str,
    ticket: &str,
    chapter_id: &str,
) -> Result<String, SourceError> {
    let parts: Vec<&str> = seed.split('.').collect();
    if parts.len() != 3 {
        return Err(SourceError::Other(
            "Invalid scramble seed format".to_owned(),
        ));
    }
    let iv = decode_hex(parts.first().ok_or(SourceError::NotFound)?)?;
    let ciphertext = decode_hex(parts.get(1).ok_or(SourceError::NotFound)?)?;
    let tag = decode_hex(parts.get(2).ok_or(SourceError::NotFound)?)?;
    if iv.len() != 12 {
        return Err(SourceError::Other(format!(
            "Invalid GCM IV length: {}",
            iv.len()
        )));
    }
    let key = Sha256::digest(format!("{ticket}:{chapter_id}").as_bytes());
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|error| SourceError::Other(format!("Invalid AES key: {error}")))?;
    let mut payload = Vec::with_capacity(ciphertext.len() + tag.len());
    payload.extend_from_slice(&ciphertext);
    payload.extend_from_slice(&tag);
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&iv), payload.as_slice())
        .map_err(|error| SourceError::Other(format!("Failed to decrypt scramble seed: {error}")))?;
    String::from_utf8(plaintext)
        .map_err(|error| SourceError::Other(format!("Invalid UTF-8 in scramble seed: {error}")))
}

fn decode_hex(input: &str) -> Result<Vec<u8>, SourceError> {
    if !input.len().is_multiple_of(2) {
        return Err(SourceError::Other(format!(
            "Unexpected hex string: {input}"
        )));
    }
    let mut out = Vec::with_capacity(input.len() / 2);
    let bytes = input.as_bytes();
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
        _ => Err(SourceError::Other(format!(
            "Unexpected hex digit: {}",
            char::from(byte)
        ))),
    }
}

pub(crate) fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push(hi << 4 | lo);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn descramble_jpeg(bytes: &[u8], seed: &str) -> Result<Vec<u8>, SourceError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("Could not guess image format: {error}")))?;
    let image = reader
        .decode()
        .map_err(|error| SourceError::Other(format!("Could not decode scrambled image: {error}")))?
        .to_rgba8();
    let unscrambled = descramble_rgba(&image, seed)?;
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    encoder
        .encode_image(&image::DynamicImage::ImageRgba8(unscrambled).to_rgb8())
        .map_err(|error| {
            SourceError::Other(format!("Could not encode descrambled image: {error}"))
        })?;
    Ok(out)
}

fn tile_order(cols: usize, rows: usize, seed: &str) -> Vec<usize> {
    let hash = seed.as_bytes().iter().fold(0_i32, |acc, &byte| {
        i32::from(byte).wrapping_add(acc.wrapping_mul(31))
    });
    let mut state = if hash == 0 {
        123_456_789_u32
    } else {
        hash.unsigned_abs()
    };
    let mut order: Vec<usize> = (0..cols.saturating_mul(rows)).collect();
    for i in (1..order.len()).rev() {
        state = state.wrapping_add(0x6D2B_79F5);
        let mut t = state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= (t ^ (t >> 7)).wrapping_mul(t | 0x3d).wrapping_add(t);
        let random = f64::from(t ^ (t >> 14)) / 4_294_967_296.0;
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "random is in [0, 1) and i + 1 fits in f64/usize"
        )]
        let j = ((random * (i + 1) as f64) as usize).min(i);
        order.swap(i, j);
    }
    order
}

fn descramble_rgba(image: &RgbaImage, seed: &str) -> Result<RgbaImage, SourceError> {
    let width = image.width();
    let height = image.height();
    let cols = (width / 175).clamp(2, width);
    let rows = (height / 250).clamp(4, height);
    let tile_width = (width / cols).max(1);
    let tile_height = (height / rows).max(1);

    let cols_usize = usize::try_from(cols)
        .map_err(|error| SourceError::Other(format!("Invalid grid columns: {error}")))?;
    let rows_usize = usize::try_from(rows)
        .map_err(|error| SourceError::Other(format!("Invalid grid rows: {error}")))?;
    let order = tile_order(cols_usize, rows_usize, seed);

    let mut result = image.clone();
    for (dst, &src) in order.iter().enumerate() {
        let src_x = u32::try_from(src % cols_usize).unwrap_or(0) * tile_width;
        let src_y = u32::try_from(src / cols_usize).unwrap_or(0) * tile_height;
        let dst_x = u32::try_from(dst % cols_usize).unwrap_or(0) * tile_width;
        let dst_y = u32::try_from(dst / cols_usize).unwrap_or(0) * tile_height;
        let tile = image.view(src_x, src_y, tile_width, tile_height);
        result
            .copy_from(&*tile, dst_x, dst_y)
            .map_err(|error| SourceError::Other(format!("Could not copy tile: {error}")))?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use aes_gcm::aead::Aead;
    use image::Rgba;

    use super::*;

    fn to_hex(bytes: &[u8]) -> String {
        use std::fmt::Write as _;
        bytes.iter().fold(String::new(), |mut acc, b| {
            let _formatted = write!(acc, "{b:02x}");
            acc
        })
    }

    #[test]
    fn percent_decode_restores_seed_characters() {
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("%E2%80%99%2B"), "’+");
        assert_eq!(percent_decode("bad%zz"), "bad%zz");
    }

    #[test]
    fn decrypt_seed_roundtrips_aes_gcm_payload() {
        let ticket = "reader-ticket-123";
        let chapter_id = "chap-42";
        let key = Sha256::digest(format!("{ticket}:{chapter_id}").as_bytes());
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let iv = [7_u8; 12];
        let encrypted = cipher
            .encrypt(Nonce::from_slice(&iv), b"seed-value".as_slice())
            .unwrap();
        let (ct, tag) = encrypted.split_at(encrypted.len() - 16);
        let encoded = format!("{}.{}.{}", to_hex(&iv), to_hex(ct), to_hex(tag));
        assert_eq!(
            decrypt_seed(&encoded, ticket, chapter_id).unwrap(),
            "seed-value"
        );
    }

    #[test]
    fn descramble_moves_tiles_and_preserves_remainder() {
        let width = 351;
        let height = 1001;
        let mut original = RgbaImage::new(width, height);
        let cols = 2_u32;
        let rows = 4_u32;
        let tw = width / cols;
        let th = height / rows;
        for idx in 0..(cols * rows) {
            let x0 = (idx % cols) * tw;
            let y0 = (idx / cols) * th;
            for y in y0..(y0 + th) {
                for x in x0..(x0 + tw) {
                    original.put_pixel(x, y, Rgba([u8::try_from(idx).unwrap(), 10, 20, 255]));
                }
            }
        }
        original.put_pixel(width - 1, height - 1, Rgba([99, 88, 77, 255]));

        let order = tile_order(2, 4, "test-seed");
        let mut scrambled = original.clone();
        for (dst, &src) in order.iter().enumerate() {
            let sx = u32::try_from(src % 2).unwrap() * tw;
            let sy = u32::try_from(src / 2).unwrap() * th;
            let dx = u32::try_from(dst % 2).unwrap() * tw;
            let dy = u32::try_from(dst / 2).unwrap() * th;
            let tile = original.view(dx, dy, tw, th);
            scrambled.copy_from(&*tile, sx, sy).unwrap();
        }
        let restored = descramble_rgba(&scrambled, "test-seed").unwrap();
        assert_eq!(restored, original);
    }
}
