use std::io::Cursor;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;
use image::codecs::png::PngEncoder;
use image::{ImageEncoder, ImageReader, RgbaImage};

const BLOCK_SALT: [u32; 8] = [88, 107, 74, 118, 82, 109, 100, 81];
const FNV_PRIME: u32 = 0x0100_0193;
const LCG_MULTIPLIER: u32 = 0x41c6_4e6d;
const LCG_INCREMENT: u32 = 12345;
const MAP_HEADER: usize = 6;

fn seed(nonce: &str) -> u32 {
    let mut state = 0x811c_9dc5_u32;
    for (index, value) in BLOCK_SALT.iter().enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        state ^= value ^ ((index << 2) + 31);
        state = state.wrapping_mul(FNV_PRIME);
    }
    for ch in nonce.chars() {
        state ^= u32::from(ch);
        state = state.wrapping_mul(FNV_PRIME);
    }
    state
}

pub(crate) fn decode_map(
    encrypted: &str,
    nonce: &str,
    count: usize,
) -> Result<Vec<u32>, SourceError> {
    let raw = STANDARD
        .decode(encrypted.trim())
        .map_err(|error| SourceError::Other(format!("invalid scramble map: {error}")))?;
    let bytes = raw
        .get(MAP_HEADER..)
        .ok_or_else(|| SourceError::Other("scramble map is shorter than its header".to_owned()))?;
    let mut state = seed(nonce);
    let mut decoded = Vec::with_capacity(bytes.len());
    for byte in bytes {
        state = state
            .wrapping_mul(LCG_MULTIPLIER)
            .wrapping_add(LCG_INCREMENT);
        decoded.push(byte ^ state.to_le_bytes()[2]);
    }
    (0..count)
        .map(|index| {
            let high = u32::from(*decoded.get(index * 2)?);
            let low = u32::from(*decoded.get(index * 2 + 1)?);
            Some((high << 8) | low)
        })
        .collect::<Option<Vec<u32>>>()
        .ok_or_else(|| SourceError::Other("scramble map is shorter than its tile count".to_owned()))
}

pub(crate) fn unscramble(
    bytes: &[u8],
    rows: u32,
    cols: u32,
    map: &[u32],
) -> Result<Vec<u8>, SourceError> {
    let image = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    let mut output = RgbaImage::new(width, height);
    if rows == 0 || cols == 0 {
        return encode_png(&image);
    }
    let tile_width = width / cols;
    let tile_height = height / rows;
    if tile_width == 0 || tile_height == 0 {
        return encode_png(&image);
    }
    for (destination, source) in map.iter().enumerate() {
        let destination = u32::try_from(destination).unwrap_or(u32::MAX);
        let source_x = (source % cols) * tile_width;
        let source_y = (source / cols) * tile_height;
        let destination_x = (destination % cols) * tile_width;
        let destination_y = (destination / cols) * tile_height;
        for y in 0..tile_height {
            for x in 0..tile_width {
                let pixel = image.get_pixel(source_x + x, source_y + y);
                output.put_pixel(destination_x + x, destination_y + y, *pixel);
            }
        }
    }
    encode_png(&output)
}

fn encode_png(image: &RgbaImage) -> Result<Vec<u8>, SourceError> {
    let (width, height) = image.dimensions();
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            image.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| SourceError::Other(format!("encode png: {error}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    fn encode_map(values: &[u32], nonce: &str) -> String {
        let mut state = seed(nonce);
        let mut plain = Vec::new();
        for value in values {
            plain.push(u8::try_from(value >> 8).unwrap());
            plain.push(u8::try_from(value & 0xff).unwrap());
        }
        let mut out = vec![0_u8; MAP_HEADER];
        for byte in plain {
            state = state
                .wrapping_mul(LCG_MULTIPLIER)
                .wrapping_add(LCG_INCREMENT);
            out.push(byte ^ state.to_le_bytes()[2]);
        }
        STANDARD.encode(&out)
    }

    #[test]
    fn map_decoding_round_trips_the_stream_cipher() {
        let nonce = "0123456789abcdef";
        let values = [53_u32, 4, 9, 0xffff, 1000];
        let encrypted = encode_map(&values, nonce);
        assert_eq!(decode_map(&encrypted, nonce, 5).unwrap(), values);
        assert!(decode_map(&encrypted, nonce, 6).is_err());
        assert!(decode_map("not base64!", nonce, 1).is_err());
    }

    #[test]
    fn unscrambling_moves_each_tile_to_its_destination() {
        let mut image = RgbaImage::new(4, 4);
        for y in 0..4_u32 {
            for x in 0..4_u32 {
                let tag = u8::try_from(y * 4 + x).unwrap();
                image.put_pixel(x, y, Rgba([tag, 0, 0, 255]));
            }
        }
        let bytes = encode_png(&image).unwrap();
        let out = unscramble(&bytes, 2, 2, &[3, 2, 1, 0]).unwrap();
        let decoded = ImageReader::new(Cursor::new(out))
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0)[0], 10);
        assert_eq!(decoded.get_pixel(1, 1)[0], 15);
        assert_eq!(decoded.get_pixel(2, 0)[0], 8);
        assert_eq!(decoded.get_pixel(2, 2)[0], 0);
    }
}
