use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImageView, ImageReader, RgbaImage};

const GRID_SIZE: usize = 4;
const JPEG_QUALITY: u8 = 90;

fn xorshift32(mut value: u32) -> u32 {
    value ^= value << 13;
    value ^= value >> 17;
    value ^= value << 5;
    value
}

fn unscrambled_coords(seed: i64) -> Vec<(usize, usize)> {
    let masked = u64::from_ne_bytes(seed.to_ne_bytes()) & 0xFFFF_FFFF;
    let mut state = u32::try_from(masked).unwrap_or(0);
    let mut pairs: Vec<(u32, usize)> = (0..GRID_SIZE * GRID_SIZE)
        .map(|source| {
            state = xorshift32(state);
            (state, source)
        })
        .collect();
    pairs.sort_by_key(|(key, _)| *key);
    pairs
        .iter()
        .enumerate()
        .map(|(dest, (_, source))| (*source, dest))
        .collect()
}

fn tile_size_v1(length: u32) -> u32 {
    ((length / 8) * 8) / 4
}

fn tile_size_v2(length: u32) -> u32 {
    (length / 32) * 8
}

pub(crate) fn descramble(bytes: &[u8], seed: i64, version: i32) -> Result<Vec<u8>, SourceError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?;
    let image = reader
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    let (tile_width, tile_height) = if version == 2 {
        (tile_size_v2(width), tile_size_v2(height))
    } else {
        (tile_size_v1(width), tile_size_v1(height))
    };
    let mut output = RgbaImage::new(width, height);
    for (source, dest) in unscrambled_coords(seed) {
        let source_x = u32::try_from(source % GRID_SIZE).unwrap_or(0) * tile_width;
        let source_y = u32::try_from(source / GRID_SIZE).unwrap_or(0) * tile_height;
        let dest_x = u32::try_from(dest % GRID_SIZE).unwrap_or(0) * tile_width;
        let dest_y = u32::try_from(dest / GRID_SIZE).unwrap_or(0) * tile_height;
        if tile_width == 0 || tile_height == 0 {
            continue;
        }
        let tile = image
            .view(source_x, source_y, tile_width, tile_height)
            .to_image();
        image::imageops::replace(&mut output, &tile, i64::from(dest_x), i64::from(dest_y));
    }
    let area_width = tile_width * u32::try_from(GRID_SIZE).unwrap_or(4);
    let area_height = tile_height * u32::try_from(GRID_SIZE).unwrap_or(4);
    if area_width < width {
        let strip = image
            .view(area_width, 0, width - area_width, height)
            .to_image();
        image::imageops::replace(&mut output, &strip, i64::from(area_width), 0);
    }
    if area_height < height {
        let strip = image
            .view(0, area_height, area_width, height - area_height)
            .to_image();
        image::imageops::replace(&mut output, &strip, 0, i64::from(area_height));
    }
    let mut encoded = Vec::new();
    let mut jpeg = JpegEncoder::new_with_quality(&mut encoded, JPEG_QUALITY);
    jpeg.encode_image(&image::DynamicImage::ImageRgba8(output).to_rgb8())
        .map_err(|error| SourceError::Other(format!("encode jpeg: {error}")))?;
    Ok(encoded)
}

pub(crate) fn split_fragment(raw: &str) -> (String, Option<i64>, Option<i32>) {
    let Some((url, fragment)) = raw.split_once('#') else {
        return (raw.to_owned(), None, None);
    };
    let (seed, version) = if let Some(value) = fragment.strip_prefix("scramble_seed_v2=") {
        (value.parse::<i64>().ok(), Some(2))
    } else if let Some(value) = fragment.strip_prefix("scramble_seed=") {
        (value.parse::<i64>().ok(), Some(1))
    } else {
        (None, None)
    };
    (url.to_owned(), seed, version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_are_a_permutation_of_the_grid() {
        let coords = unscrambled_coords(734_453_155);
        assert_eq!(coords.len(), 16);
        let mut sources: Vec<usize> = coords.iter().map(|(source, _)| *source).collect();
        sources.sort_unstable();
        assert_eq!(sources, (0..16).collect::<Vec<_>>());
        let coords_again = unscrambled_coords(734_453_155);
        assert_eq!(coords, coords_again);
        assert_ne!(coords, unscrambled_coords(734_453_156));
    }

    #[test]
    fn fragments_split_into_seed_and_version() {
        assert_eq!(
            split_fragment("https://cdn/a.jpg#scramble_seed_v2=734453155"),
            ("https://cdn/a.jpg".to_owned(), Some(734_453_155), Some(2))
        );
        assert_eq!(
            split_fragment("https://cdn/a.jpg#scramble_seed=42"),
            ("https://cdn/a.jpg".to_owned(), Some(42), Some(1))
        );
        assert_eq!(
            split_fragment("https://cdn/a.jpg"),
            ("https://cdn/a.jpg".to_owned(), None, None)
        );
    }
}
