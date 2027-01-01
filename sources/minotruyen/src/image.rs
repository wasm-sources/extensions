use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImage, GenericImageView, ImageReader, RgbaImage};
use std::io::Cursor;

const JPEG_QUALITY: u8 = 90;

#[must_use]
pub(crate) fn strips(fragment: &str) -> Vec<(u32, u32)> {
    let Some(map) = fragment.strip_prefix("mino:") else {
        return Vec::new();
    };
    map.split(',')
        .filter_map(|token| {
            let (dest_y, height) = token.split_once('-')?;
            let dest_y = dest_y.parse::<u32>().ok()?;
            let height = height.parse::<u32>().ok()?;
            (height > 0).then_some((dest_y, height))
        })
        .collect()
}

pub(crate) fn descramble(data: &[u8], fragment: &str) -> Result<Vec<u8>, SourceError> {
    let strips = strips(fragment);
    if strips.is_empty() {
        return Ok(data.to_vec());
    }
    let source = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let unscrambled = unscramble(&source, &strips)?;

    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgba8(unscrambled).to_rgb8())
        .map_err(|error| SourceError::Other(format!("encode image: {error}")))?;
    Ok(out)
}

fn unscramble(source: &RgbaImage, strips: &[(u32, u32)]) -> Result<RgbaImage, SourceError> {
    let width = source.width();
    let height = source.height();
    let mut result = RgbaImage::new(width, height);
    let mut source_y = 0_u32;
    for &(dest_y, strip_height) in strips {
        if source_y >= height || dest_y >= height {
            break;
        }
        let draw_height = strip_height.min(height - source_y).min(height - dest_y);
        if draw_height == 0 {
            source_y += strip_height;
            continue;
        }
        let strip = source.view(0, source_y, width, draw_height);
        result
            .copy_from(&*strip, 0, dest_y)
            .map_err(|error| SourceError::Other(format!("copy strip: {error}")))?;
        source_y += strip_height;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn strip_maps_parse_only_valid_pairs() {
        assert_eq!(strips("mino:0-3,3-2"), vec![(0, 3), (3, 2)]);
        assert_eq!(strips("mino:0-0,-1-2,5-"), Vec::new());
        assert_eq!(strips("other:0-3"), Vec::new());
    }

    #[test]
    fn strips_are_copied_top_to_bottom() {
        let mut source = RgbaImage::new(1, 4);
        for (_, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = Rgba([u8::try_from(y).unwrap(), 0, 0, 255]);
        }
        let result = unscramble(&source, &[(2, 2), (0, 2)]).unwrap();
        assert_eq!(*result.get_pixel(0, 2), Rgba([0, 0, 0, 255]));
        assert_eq!(*result.get_pixel(0, 3), Rgba([1, 0, 0, 255]));
        assert_eq!(*result.get_pixel(0, 0), Rgba([2, 0, 0, 255]));
        assert_eq!(*result.get_pixel(0, 1), Rgba([3, 0, 0, 255]));
    }
}
