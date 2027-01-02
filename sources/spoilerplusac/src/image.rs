use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::webp::WebPEncoder;
use image::{ColorType, GenericImage, GenericImageView, ImageEncoder, ImageReader, RgbaImage};
use url::Url;

const GRID: u32 = 4;
const GRID_USIZE: usize = 4;

pub(crate) fn parse_cell_order(url: &str) -> Option<Vec<usize>> {
    let parsed = Url::parse(url).ok()?;
    let fragment = parsed.fragment()?;
    let order: Option<Vec<usize>> = fragment
        .split(',')
        .map(|part| part.trim().parse::<usize>().ok())
        .collect();
    order.filter(|items| !items.is_empty())
}

pub(crate) fn descramble(data: &[u8], order: &[usize]) -> Result<Vec<u8>, SourceError> {
    let scrambled = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let result = unscramble(&scrambled, order)?;
    let mut out = Vec::new();
    WebPEncoder::new_lossless(&mut out)
        .write_image(
            result.as_raw(),
            result.width(),
            result.height(),
            ColorType::Rgba8.into(),
        )
        .map_err(|error| SourceError::Other(format!("encode webp: {error}")))?;
    Ok(out)
}

fn unscramble(scrambled: &RgbaImage, order: &[usize]) -> Result<RgbaImage, SourceError> {
    let width = scrambled.width();
    let height = scrambled.height();
    let cell_width = width / GRID;
    let cell_height = height / GRID;
    let mut result = scrambled.clone();
    if cell_width == 0 || cell_height == 0 {
        return Ok(result);
    }
    for (index, &from) in order.iter().enumerate() {
        let src_x = u32::try_from(from % GRID_USIZE).unwrap_or(0) * cell_width;
        let src_y = u32::try_from(from / GRID_USIZE).unwrap_or(0) * cell_height;
        let dst_x = u32::try_from(index % GRID_USIZE).unwrap_or(0) * cell_width;
        let dst_y = u32::try_from(index / GRID_USIZE).unwrap_or(0) * cell_height;
        if src_x + cell_width > width
            || src_y + cell_height > height
            || dst_x + cell_width > width
            || dst_y + cell_height > height
        {
            continue;
        }
        let tile = scrambled.view(src_x, src_y, cell_width, cell_height);
        result
            .copy_from(&*tile, dst_x, dst_y)
            .map_err(|error| SourceError::Other(format!("copy cell: {error}")))?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn parses_cell_order_from_fragment() {
        assert_eq!(
            parse_cell_order("https://cdn.example/img#0,1,2,3"),
            Some(vec![0, 1, 2, 3])
        );
        assert_eq!(parse_cell_order("https://cdn.example/img"), None);
    }

    #[test]
    fn unscrambles_four_by_four_grid() {
        let mut source = RgbaImage::new(8, 8);
        for cell in 0_u8..16 {
            let cx = u32::from(cell % 4) * 2;
            let cy = u32::from(cell / 4) * 2;
            for dy in 0..2 {
                for dx in 0..2 {
                    source.put_pixel(cx + dx, cy + dy, Rgba([cell, 0, 0, 255]));
                }
            }
        }
        let order: Vec<usize> = (0..16).rev().collect();
        let unscrambled = unscramble(&source, &order).unwrap();
        assert_eq!(*unscrambled.get_pixel(0, 0), Rgba([15, 0, 0, 255]));
        assert_eq!(*unscrambled.get_pixel(6, 6), Rgba([0, 0, 0, 255]));
    }
}
