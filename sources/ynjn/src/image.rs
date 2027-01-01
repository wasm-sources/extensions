use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImage, GenericImageView, RgbImage};
use percent_encoding::percent_decode_str;

pub(crate) fn split_url(url: &str) -> (&str, bool) {
    let Some((path, fragment)) = url.split_once('#') else {
        return (url, false);
    };
    (
        path,
        percent_decode_str(fragment).decode_utf8_lossy() == "scramble",
    )
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<u8>, SourceError> {
    let image = image::load_from_memory(bytes)
        .map_err(|error| SourceError::Other(format!("failed to decode image: {error}")))?
        .to_rgb8();
    let restored = transpose_tiles(&image)?;
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&restored)
        .map_err(|error| SourceError::Other(format!("failed to encode JPEG: {error}")))?;
    Ok(jpeg)
}

fn transpose_tiles(image: &RgbImage) -> Result<RgbImage, SourceError> {
    let (width, height) = image.dimensions();
    let tile_width = width / 4;
    let tile_height = height / 4;
    let mut restored = image.clone();
    if tile_width > 0 && tile_height > 0 {
        for row in 0..4 {
            for column in 0..4 {
                let tile = image.view(
                    column * tile_width,
                    row * tile_height,
                    tile_width,
                    tile_height,
                );
                restored
                    .copy_from(&*tile, row * tile_width, column * tile_height)
                    .map_err(|error| {
                        SourceError::Other(format!("failed to copy image tile: {error}"))
                    })?;
            }
        }
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat, Rgb};

    use super::*;

    #[test]
    fn transposes_rectangular_tiles_and_leaves_right_and_bottom_edges() {
        let mut source = RgbImage::new(9, 13);
        source.put_pixel(6, 3, Rgb([1, 2, 3]));
        source.put_pixel(8, 2, Rgb([4, 5, 6]));
        source.put_pixel(1, 12, Rgb([7, 8, 9]));
        let decoded = transpose_tiles(&source).unwrap();
        assert_eq!(decoded.get_pixel(2, 9), &Rgb([1, 2, 3]));
        assert_eq!(decoded.get_pixel(8, 2), &Rgb([4, 5, 6]));
        assert_eq!(decoded.get_pixel(1, 12), &Rgb([7, 8, 9]));
        assert_eq!(transpose_tiles(&decoded).unwrap(), source);
    }

    #[test]
    fn converts_webp_pages_into_jpeg() {
        let pixels = RgbImage::from_pixel(16, 20, Rgb([120, 140, 160]));
        let mut input = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(pixels)
            .write_to(&mut input, ImageFormat::WebP)
            .unwrap();
        let jpeg = decode(input.get_ref()).unwrap();
        assert_eq!(image::guess_format(&jpeg).unwrap(), ImageFormat::Jpeg);
        assert_eq!(
            image::load_from_memory(&jpeg).unwrap().dimensions(),
            (16, 20)
        );
    }
}
