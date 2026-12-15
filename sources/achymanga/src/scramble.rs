use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImage, GenericImageView, ImageReader, RgbaImage};

const GRID: u32 = 4;
const TILE_STEP: u32 = 8;
const JPEG_QUALITY: u8 = 90;

pub fn descramble_jpeg(bytes: &[u8], permutation: &[usize]) -> Result<Vec<u8>, SourceError> {
    let image = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("could not guess image format: {error}")))?
        .decode()
        .map_err(|error| SourceError::Other(format!("could not decode image: {error}")))?
        .to_rgba8();
    let unscrambled = unscramble(&image, permutation)?;
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgba8(unscrambled).to_rgb8())
        .map_err(|error| SourceError::Other(format!("could not encode image: {error}")))?;
    Ok(out)
}

fn unscramble(image: &RgbaImage, permutation: &[usize]) -> Result<RgbaImage, SourceError> {
    let (width, height) = image.dimensions();
    let tile_width = TILE_STEP * (width / (GRID * TILE_STEP));
    let tile_height = TILE_STEP * (height / (GRID * TILE_STEP));
    let mut result = image.clone();
    if tile_width == 0 || tile_height == 0 {
        return Ok(result);
    }
    for (tile, &original) in permutation.iter().enumerate() {
        let (source_x, source_y) = tile_origin(tile, tile_width, tile_height)?;
        let (target_x, target_y) = tile_origin(original, tile_width, tile_height)?;
        if source_x + tile_width > width
            || source_y + tile_height > height
            || target_x + tile_width > width
            || target_y + tile_height > height
        {
            return Err(SourceError::Other(format!(
                "tile {tile} to {original} is outside the image"
            )));
        }
        let region = image.view(source_x, source_y, tile_width, tile_height);
        result
            .copy_from(&*region, target_x, target_y)
            .map_err(|error| SourceError::Other(format!("could not copy tile: {error}")))?;
    }
    Ok(result)
}

fn tile_origin(index: usize, tile_width: u32, tile_height: u32) -> Result<(u32, u32), SourceError> {
    let column = u32::try_from(index % GRID as usize)
        .map_err(|error| SourceError::Other(format!("tile column: {error}")))?;
    let row = u32::try_from(index / GRID as usize)
        .map_err(|error| SourceError::Other(format!("tile row: {error}")))?;
    Ok((column * tile_width, row * tile_height))
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    fn gradient(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            Rgba([
                u8::try_from(x % 256).unwrap_or_default(),
                u8::try_from(y % 256).unwrap_or_default(),
                0,
                255,
            ])
        })
    }

    #[test]
    fn identity_permutation_keeps_pixels() {
        let image = gradient(64, 64);
        let permutation: Vec<usize> = (0..16).collect();
        let result = unscramble(&image, &permutation).ok();
        assert_eq!(result.as_ref(), Some(&image));
    }

    #[test]
    fn swapping_two_tiles_moves_their_pixels() {
        let image = gradient(64, 64);
        let mut permutation: Vec<usize> = (0..16).collect();
        permutation.swap(0, 1);
        let result = unscramble(&image, &permutation).ok();
        let Some(result) = result else {
            panic!("unscramble failed");
        };
        assert_eq!(result.get_pixel(16, 0), image.get_pixel(0, 0));
        assert_eq!(result.get_pixel(0, 0), image.get_pixel(16, 0));
    }

    #[test]
    fn small_images_are_returned_unchanged() {
        let image = gradient(16, 16);
        let permutation: Vec<usize> = (0..16).rev().collect();
        let result = unscramble(&image, &permutation).ok();
        assert_eq!(result.as_ref(), Some(&image));
    }
}
