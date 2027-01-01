use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImage, GenericImageView, ImageReader, RgbaImage};

const DIVIDE_NUM: u32 = 4;
const MULTIPLE_NUM: u32 = 8;
const JPEG_QUALITY: u8 = 90;

pub(crate) fn unscramble_jpeg(bytes: &[u8]) -> Result<Vec<u8>, SourceError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?;
    let image = reader
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let unscrambled = unscramble_rgba(&image)?;
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    encoder
        .encode_image(&image::DynamicImage::ImageRgba8(unscrambled).to_rgb8())
        .map_err(|error| SourceError::Other(format!("encode jpeg: {error}")))?;
    Ok(out)
}

fn unscramble_rgba(image: &RgbaImage) -> Result<RgbaImage, SourceError> {
    let width = image.width();
    let height = image.height();
    let block_width = (width / (DIVIDE_NUM * MULTIPLE_NUM)) * MULTIPLE_NUM;
    let block_height = (height / (DIVIDE_NUM * MULTIPLE_NUM)) * MULTIPLE_NUM;
    let mut result = image.clone();
    if block_width == 0 || block_height == 0 {
        return Ok(result);
    }
    for index in 0..(DIVIDE_NUM * DIVIDE_NUM) {
        let dst_block_index = (index % DIVIDE_NUM) * DIVIDE_NUM + (index / DIVIDE_NUM);
        let src_x = (index % DIVIDE_NUM) * block_width;
        let src_y = (index / DIVIDE_NUM) * block_height;
        let dst_x = (dst_block_index % DIVIDE_NUM) * block_width;
        let dst_y = (dst_block_index / DIVIDE_NUM) * block_height;
        let tile = image.view(src_x, src_y, block_width, block_height);
        result
            .copy_from(&*tile, dst_x, dst_y)
            .map_err(|error| SourceError::Other(format!("copy tile: {error}")))?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn unscramble_transposes_4x4_blocks_and_is_its_own_inverse() {
        let width = 32;
        let height = 32;
        let mut img = RgbaImage::new(width, height);
        for by in 0..DIVIDE_NUM {
            for bx in 0..DIVIDE_NUM {
                let tag = u8::try_from(by * DIVIDE_NUM + bx).unwrap();
                for dy in 0..MULTIPLE_NUM {
                    for dx in 0..MULTIPLE_NUM {
                        img.put_pixel(
                            bx * MULTIPLE_NUM + dx,
                            by * MULTIPLE_NUM + dy,
                            Rgba([tag, 0, 0, 255]),
                        );
                    }
                }
            }
        }
        let once = unscramble_rgba(&img).unwrap();
        assert_eq!(once.get_pixel(0, 8)[0], 1);
        assert_eq!(once.get_pixel(8, 0)[0], 4);
        let twice = unscramble_rgba(&once).unwrap();
        assert_eq!(twice, img);
    }
}
