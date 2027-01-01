use base64::Engine as _;
use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImage, GenericImageView, ImageReader, RgbaImage};
use std::io::Cursor;

use crate::dto::ContentResponse;

const JPEG_QUALITY: u8 = 90;
const LCG_MODULUS: i64 = 131_071;

pub(crate) fn descramble(data: &[u8], scene_no: i32) -> Result<Vec<u8>, SourceError> {
    let content: ContentResponse = serde_json::from_slice(data)
        .map_err(|error| SourceError::Other(format!("parse content: {error}")))?;
    let scene = content
        .scenes
        .iter()
        .find(|scene| scene.scene_no == scene_no)
        .ok_or_else(|| SourceError::Other(format!("missing scene {scene_no}")))?;
    let image = scene
        .images
        .first()
        .ok_or_else(|| SourceError::Other(format!("scene {scene_no} has no image")))?;

    let cleaned: String = image
        .img_base64
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let raw = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?;
    let decoded = ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();

    let unscrambled = unscramble(&decoded, image.key, image.width, image.height)?;

    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgba8(unscrambled).to_rgb8())
        .map_err(|error| SourceError::Other(format!("encode image: {error}")))?;
    Ok(out)
}

fn unscramble(
    source: &RgbaImage,
    key: i64,
    dst_width: u32,
    dst_height: u32,
) -> Result<RgbaImage, SourceError> {
    let src_width = source.width();
    let src_height = source.height();
    let block = if src_width > 1000 || src_height > 1000 {
        96
    } else if src_width > 300 || src_height > 300 {
        64
    } else {
        32
    };
    let inner = block - 2;
    let cols = src_width / block;
    let rows = src_height / block;
    let total = cols * rows;
    if total == 0 {
        return Ok(source.clone());
    }

    let mut lcg = key;
    let mut available: Vec<u32> = (0..total).collect();
    let mut result = RgbaImage::new(cols * inner, rows * inner);
    for t in 0..total {
        lcg = (lcg * 8741 + 30873) % LCG_MODULUS;
        let len = i64::try_from(available.len()).unwrap_or(i64::MAX).max(1);
        let pick = usize::try_from(lcg.rem_euclid(len)).unwrap_or(0);
        let source_index = available.remove(pick);

        let src_x = (source_index % cols) * block + 1;
        let src_y = (source_index / cols) * block + 1;
        let dst_x = (t % cols) * inner;
        let dst_y = (t / cols) * inner;
        let tile = source.view(src_x, src_y, inner, inner);
        result
            .copy_from(&*tile, dst_x, dst_y)
            .map_err(|error| SourceError::Other(format!("copy tile: {error}")))?;
    }

    let width = result.width().min(dst_width);
    let height = result.height().min(dst_height);
    if width == result.width() && height == result.height() {
        return Ok(result);
    }
    Ok(image::imageops::crop_imm(&result, 0, 0, width, height).to_image())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(key: i64, total: u32) -> Vec<u32> {
        let mut lcg = key;
        let mut available: Vec<u32> = (0..total).collect();
        let mut picked = Vec::new();
        while !available.is_empty() {
            lcg = (lcg * 8741 + 30873) % LCG_MODULUS;
            let len = i64::try_from(available.len()).unwrap();
            let pick = usize::try_from(lcg.rem_euclid(len)).unwrap();
            picked.push(available.remove(pick));
        }
        picked
    }

    #[test]
    fn the_lcg_produces_a_permutation_of_the_tiles() {
        let picked = order(1_508_898, 9);
        let mut sorted = picked.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..9).collect::<Vec<_>>());
        assert_eq!(order(1_508_898, 9), picked);
        assert_ne!(order(1, 9), picked);
    }

    #[test]
    fn a_single_tile_is_copied_unchanged() {
        let mut source = RgbaImage::new(32, 32);
        for (x, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = image::Rgba([
                u8::try_from(x % 256).unwrap(),
                u8::try_from(y % 256).unwrap(),
                7,
                255,
            ]);
        }
        let result = unscramble(&source, 5, 30, 30).unwrap();
        assert_eq!(result.dimensions(), (30, 30));
        assert_eq!(result.get_pixel(0, 0), source.get_pixel(1, 1));
        assert_eq!(result.get_pixel(29, 29), source.get_pixel(30, 30));
    }
}
