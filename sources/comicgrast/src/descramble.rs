use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageReader, RgbaImage};

use crate::seed_random::SeedRandom;

const JPEG_QUALITY: u8 = 90;

#[derive(Clone, Copy)]
struct Slice {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "image dimensions are far below f32's exact integer range"
)]
pub(crate) fn unscramble(
    image: &[u8],
    slice_count: f32,
    seed: &str,
) -> Result<Vec<u8>, SourceError> {
    let source = ImageReader::new(Cursor::new(image))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(error.to_string()))?
        .decode()
        .map_err(|error| SourceError::Other(error.to_string()))?
        .to_rgba8();
    let (width, height) = source.dimensions();
    let slice_size = width.max(height) as f32 / slice_count;
    let result = unscramble_image(&source, slice_size, seed);
    let mut output = Vec::new();
    JpegEncoder::new_with_quality(&mut output, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgb8(
            DynamicImage::ImageRgba8(result).to_rgb8(),
        ))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(output)
}

fn unscramble_image(source: &RgbaImage, slice_size: f32, seed: &str) -> RgbaImage {
    let (width, height) = source.dimensions();
    let mut result = RgbaImage::new(width, height);
    for group in slices(i64::from(width), i64::from(height), slice_size) {
        let mut rng = SeedRandom::new(seed);
        let shuffled = rng.shuffle(group.len());
        let cols = cols_in_group(&group);
        let Some(first) = group.first() else {
            continue;
        };
        let group_x = first.x;
        let group_y = first.y;
        for (dest, source_index) in group.iter().zip(shuffled) {
            let row = i64::try_from(source_index / cols).unwrap_or(0);
            let col = i64::try_from(source_index % cols).unwrap_or(0);
            copy_rect(
                source,
                &mut result,
                (group_x + col * dest.width, group_y + row * dest.height),
                (dest.x, dest.y),
                (dest.width, dest.height),
            );
        }
    }
    result
}

fn copy_rect(
    source: &RgbaImage,
    result: &mut RgbaImage,
    from: (i64, i64),
    to: (i64, i64),
    size: (i64, i64),
) {
    for dy in 0..size.1 {
        for dx in 0..size.0 {
            let (Some(sx), Some(sy)) = (
                u32::try_from(from.0 + dx).ok(),
                u32::try_from(from.1 + dy).ok(),
            ) else {
                continue;
            };
            let (Some(tx), Some(ty)) =
                (u32::try_from(to.0 + dx).ok(), u32::try_from(to.1 + dy).ok())
            else {
                continue;
            };
            if let (Some(pixel), Some(target)) = (
                source.get_pixel_checked(sx, sy),
                result.get_pixel_mut_checked(tx, ty),
            ) {
                *target = *pixel;
            }
        }
    }
}

fn cols_in_group(group: &[Slice]) -> usize {
    if group.len() == 1 {
        return 1;
    }
    let Some(first) = group.first() else {
        return 0;
    };
    let first_y = first.y;
    group
        .iter()
        .position(|slice| slice.y != first_y)
        .unwrap_or(group.len())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "slice geometry follows the Kotlin Float and Int arithmetic of the original"
)]
fn slices(width: i64, height: i64, slice_size: f32) -> Vec<Vec<Slice>> {
    let cols = (width as f32 / slice_size).ceil();
    let rows = (height as f32 / slice_size).ceil();
    let total = (cols * rows) as i64;
    let vertical = cols as i64;
    let mut keys: Vec<String> = Vec::new();
    let mut groups: Vec<Vec<Slice>> = Vec::new();
    for index in 0..total {
        let row = ((index as f64) / (vertical as f64)).floor() as i64;
        let col = index - row * vertical;
        let x = (col as f32 * slice_size) as i64;
        let y = (row as f32 * slice_size) as i64;
        let w = if x as f32 + slice_size <= width as f32 {
            slice_size as i64
        } else {
            width - x
        };
        let h = if y as f32 + slice_size <= height as f32 {
            slice_size as i64
        } else {
            height - y
        };
        let key = format!("{w}-{h}");
        let slice = Slice {
            x,
            y,
            width: w,
            height: h,
        };
        if let Some(group) = keys
            .iter()
            .position(|existing| *existing == key)
            .and_then(|position| groups.get_mut(position))
        {
            group.push(slice);
        } else {
            keys.push(key);
            groups.push(vec![slice]);
        }
    }
    groups
}
