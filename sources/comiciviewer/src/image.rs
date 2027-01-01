use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImage, GenericImageView, RgbImage};

const GRID_SIZE: u32 = 4;
const JPEG_QUALITY: u8 = 90;

pub(crate) fn parse_scramble(url: &str) -> Option<Vec<u32>> {
    let fragment = url.split_once('#')?.1;
    let raw = fragment.strip_prefix("scramble=")?;
    let trimmed = raw.trim_matches(|c| c == '[' || c == ']');
    trimmed
        .split(',')
        .map(|part| part.trim().parse::<u32>().ok())
        .collect()
}

pub(crate) fn unscramble_jpeg(bytes: &[u8], tiles: &[u32]) -> Result<Vec<u8>, SourceError> {
    let image = image::load_from_memory(bytes)
        .map_err(|error| SourceError::Other(format!("failed to decode image: {error}")))?
        .to_rgb8();
    let (width, height) = image.dimensions();
    let tile_width = width / GRID_SIZE;
    let tile_height = height / GRID_SIZE;
    let tile_area_width = tile_width * GRID_SIZE;
    let tile_area_height = tile_height * GRID_SIZE;

    let mut result = RgbImage::new(width, height);
    for (dest_idx, &source_idx) in tiles.iter().enumerate() {
        let dest_idx = u32::try_from(dest_idx)
            .map_err(|_error| SourceError::Other("scramble tile index overflow".to_owned()))?;
        let dest_x = (dest_idx / GRID_SIZE) * tile_width;
        let dest_y = (dest_idx % GRID_SIZE) * tile_height;
        let source_x = (source_idx / GRID_SIZE) * tile_width;
        let source_y = (source_idx % GRID_SIZE) * tile_height;
        let view = image.view(source_x, source_y, tile_width, tile_height);
        result
            .copy_from(&*view, dest_x, dest_y)
            .map_err(|error| SourceError::Other(format!("failed to copy tile: {error}")))?;
    }

    if tile_area_width < width {
        let strip = image.view(tile_area_width, 0, width - tile_area_width, height);
        result
            .copy_from(&*strip, tile_area_width, 0)
            .map_err(|error| SourceError::Other(format!("failed to copy right strip: {error}")))?;
    }
    if tile_area_height < height {
        let strip = image.view(
            0,
            tile_area_height,
            tile_area_width,
            height - tile_area_height,
        );
        result
            .copy_from(&*strip, 0, tile_area_height)
            .map_err(|error| SourceError::Other(format!("failed to copy bottom strip: {error}")))?;
    }

    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(Cursor::new(&mut out), JPEG_QUALITY);
    encoder
        .encode_image(&result)
        .map_err(|error| SourceError::Other(format!("failed to encode jpeg: {error}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    #[test]
    fn parse_scramble_extracts_tile_indices() {
        assert_eq!(
            parse_scramble("https://cdn.example.com/p.jpg#scramble=[0, 1, 2, 3]"),
            Some(vec![0, 1, 2, 3])
        );
        assert_eq!(parse_scramble("https://cdn.example.com/p.jpg"), None);
        assert_eq!(
            parse_scramble("https://cdn.example.com/p.jpg#other=1"),
            None
        );
    }

    #[test]
    fn unscramble_jpeg_reorders_tiles_and_preserves_remainder_strips() {
        let mut img = RgbImage::new(10, 10);
        for y in 0..10 {
            for x in 0..10 {
                let col = (x / 2).min(3);
                let row = (y / 2).min(3);
                let v = if x >= 8 || y >= 8 {
                    250
                } else {
                    u8::try_from((col * 4 + row) * 15).unwrap()
                };
                img.put_pixel(x, y, Rgb([v, v, v]));
            }
        }
        let mut encoded = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut encoded), image::ImageFormat::Png)
            .unwrap();

        let tiles: Vec<u32> = (0..16).rev().collect();
        let out_bytes = unscramble_jpeg(&encoded, &tiles).unwrap();
        let decoded = image::load_from_memory(&out_bytes).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (10, 10));
        assert!(decoded.get_pixel(0, 0)[0] > 200);
        assert!(decoded.get_pixel(9, 9)[0] > 230);
    }
}
