use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::webp::WebPEncoder;
use image::{ColorType, GenericImage, GenericImageView, ImageReader, RgbaImage};

const GRID: usize = 5;

pub(crate) fn unshuffle_webp(bytes: &[u8], seed: i64) -> Result<Vec<u8>, SourceError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("Could not load the image: {error}")))?;
    let source = reader
        .decode()
        .map_err(|error| SourceError::Other(format!("Could not load the image: {error}")))?
        .to_rgba8();
    let unshuffled = unshuffle_rgba(&source, seed)?;
    let mut out = Vec::new();
    let encoder = WebPEncoder::new_lossless(&mut out);
    encoder
        .encode(
            unshuffled.as_raw(),
            unshuffled.width(),
            unshuffled.height(),
            ColorType::Rgba8.into(),
        )
        .map_err(|error| SourceError::Other(format!("Could not load the image: {error}")))?;
    Ok(out)
}

fn unshuffle_rgba(source: &RgbaImage, seed: i64) -> Result<RgbaImage, SourceError> {
    let grid_u32 = u32::try_from(GRID).unwrap_or(5);
    let tile_width = source.width() / grid_u32;
    let tile_height = source.height() / grid_u32;
    if tile_width == 0 || tile_height == 0 {
        return Ok(source.clone());
    }
    let mut result = source.clone();
    for (position, tile) in order(seed).into_iter().enumerate() {
        let src_x = u32::try_from(tile % GRID).unwrap_or(0) * tile_width;
        let src_y = u32::try_from(tile / GRID).unwrap_or(0) * tile_height;
        let dst_x = u32::try_from(position % GRID).unwrap_or(0) * tile_width;
        let dst_y = u32::try_from(position / GRID).unwrap_or(0) * tile_height;
        let view = source.view(src_x, src_y, tile_width, tile_height);
        result
            .copy_from(&*view, dst_x, dst_y)
            .map_err(|error| SourceError::Other(format!("Could not load the image: {error}")))?;
    }
    Ok(result)
}

fn order(seed: i64) -> [usize; GRID * GRID] {
    let count = GRID * GRID;
    let count_u64 = u64::try_from(count).unwrap_or(25);
    let mut order = [0_usize; GRID * GRID];
    for (index, slot) in order.iter_mut().enumerate() {
        *slot = index;
    }
    let mut state = seed.cast_unsigned();
    for index in 0..count {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let swap = usize::try_from((state >> 32) % count_u64).unwrap_or(0);
        order.swap(index, swap);
    }
    order
}
