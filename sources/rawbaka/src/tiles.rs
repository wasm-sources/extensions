use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImage, GenericImageView, ImageReader, RgbaImage};

const GRID: u32 = 3;
const JPEG_QUALITY: u8 = 90;

pub(crate) fn descramble_jpeg(bytes: &[u8], order: &[u32]) -> Result<Vec<u8>, SourceError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?;
    let image = reader.decode().map_err(|_error| SourceError::Io {
        host_unreachable: false,
    })?;
    let image = image.to_rgba8();
    if image.width() < GRID || image.height() < GRID {
        return Ok(bytes.to_vec());
    }
    let result = descramble_rgba(&image, order)?;
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    encoder
        .encode_image(&image::DynamicImage::ImageRgba8(result).to_rgb8())
        .map_err(|error| SourceError::Other(format!("encode jpeg: {error}")))?;
    Ok(out)
}

fn descramble_rgba(image: &RgbaImage, order: &[u32]) -> Result<RgbaImage, SourceError> {
    let tile_width = image.width() / GRID;
    let tile_height = image.height() / GRID;
    let mut result = RgbaImage::new(image.width(), image.height());
    for (tile, original) in order.iter().enumerate() {
        let tile = u32::try_from(tile).unwrap_or(u32::MAX);
        let left = tile % GRID * tile_width;
        let top = tile / GRID * tile_height;
        let dest_left = original % GRID * tile_width;
        let dest_top = original / GRID * tile_height;
        result
            .copy_from(
                &*image.view(left, top, tile_width, tile_height),
                dest_left,
                dest_top,
            )
            .map_err(|error| SourceError::Other(format!("copy tile: {error}")))?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgba};

    use super::*;

    fn tiles() -> RgbaImage {
        let mut image = RgbaImage::new(9, 9);
        let grid = usize::try_from(GRID).unwrap();
        for (index, pixel) in image.pixels_mut().enumerate() {
            let x = index % 9;
            let y = index / 9;
            let tile = u8::try_from(y / grid * grid + x / grid).unwrap();
            *pixel = Rgba([tile * 20, 0, 0, 255]);
        }
        image
    }

    #[test]
    fn descrambling_draws_each_tile_at_its_order_position() {
        let order = [2, 5, 8, 4, 3, 1, 7, 6, 0];
        let result = descramble_rgba(&tiles(), &order).unwrap();
        let tile = |x: u32, y: u32| result.get_pixel(x, y)[0] / 20;
        assert_eq!(tile(0, 0), 8);
        assert_eq!(tile(3, 0), 5);
        assert_eq!(tile(6, 0), 0);
        assert_eq!(tile(0, 3), 4);
        assert_eq!(tile(3, 3), 3);
        assert_eq!(tile(0, 6), 7);
        assert_eq!(tile(6, 6), 2);
    }

    #[test]
    fn descrambled_png_comes_back_as_a_decodable_jpeg() {
        let mut bytes = Vec::new();
        tiles()
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        let out = descramble_jpeg(&bytes, &[0, 1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(out.get(..2).unwrap(), &[0xFF, 0xD8]);
    }
}
