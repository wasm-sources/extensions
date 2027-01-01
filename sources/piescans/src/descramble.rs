use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{crop_imm, replace};
use image::{DynamicImage, ImageReader, RgbaImage};
use serde::{Deserialize, Serialize};

const JPEG_QUALITY: u8 = 95;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Scramble {
    pub cols: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub tiles: Vec<u32>,
}

pub(crate) fn descramble(bytes: &[u8], scramble: &Scramble) -> Result<Vec<u8>, SourceError> {
    let source = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(error.to_string()))?
        .decode()
        .map_err(|_error| SourceError::Other("Failed to decode image".to_owned()))?
        .to_rgba8();
    let output = assemble(&source, scramble);
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgba8(output).to_rgb8())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(encoded)
}

fn assemble(source: &RgbaImage, scramble: &Scramble) -> RgbaImage {
    let mut output = source.clone();
    let cols = scramble.cols.max(1);
    for (from, to) in (0_u32..).zip(&scramble.tiles) {
        let (sx, sy) = tile_origin(from, cols, scramble);
        let (dx, dy) = tile_origin(*to, cols, scramble);
        let width = scramble.tile_width.min(source.width().saturating_sub(sx));
        let height = scramble.tile_height.min(source.height().saturating_sub(sy));
        if width == 0 || height == 0 {
            continue;
        }
        let tile = crop_imm(source, sx, sy, width, height).to_image();
        replace(&mut output, &tile, i64::from(dx), i64::from(dy));
    }
    output
}

fn tile_origin(index: u32, cols: u32, scramble: &Scramble) -> (u32, u32) {
    (
        index % cols * scramble.tile_width,
        index / cols * scramble.tile_height,
    )
}
