use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::crop_imm;
use image::{DynamicImage, ImageReader, RgbaImage};

const JPEG_QUALITY: u8 = 90;

pub(crate) fn descramble(image: &[u8], parts: u32) -> Result<Vec<u8>, SourceError> {
    let source = ImageReader::new(Cursor::new(image))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(error.to_string()))?
        .decode()
        .map_err(|error| SourceError::Other(error.to_string()))?
        .to_rgba8();
    let result = assemble(&source, parts.max(1));
    let mut output = Vec::new();
    JpegEncoder::new_with_quality(&mut output, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgb8(
            DynamicImage::ImageRgba8(result).to_rgb8(),
        ))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(output)
}

fn assemble(source: &RgbaImage, parts: u32) -> RgbaImage {
    let width = source.width();
    let height = source.height();
    let mut result = RgbaImage::new(width, height);
    for part in 1..=parts {
        if height >= 4000 {
            let strip_width = width / parts;
            copy(
                source,
                &mut result,
                strip_width * (part - 1),
                strip_width * (part - 1),
                strip_width,
            );
        } else if part == parts {
            let strip_width = width - (width / parts) * (parts - 1);
            copy(source, &mut result, 0, width - strip_width, strip_width);
        } else {
            let strip_width = width / parts;
            copy(
                source,
                &mut result,
                width - strip_width * part,
                strip_width * (part - 1),
                strip_width,
            );
        }
    }
    result
}

fn copy(source: &RgbaImage, result: &mut RgbaImage, source_x: u32, dest_x: u32, width: u32) {
    if width == 0 {
        return;
    }
    let strip = crop_imm(source, source_x, 0, width, source.height()).to_image();
    image::imageops::replace(result, &strip, i64::from(dest_x), 0);
}
