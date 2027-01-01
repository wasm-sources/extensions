use std::io::Cursor;

use base64::{Engine, engine::general_purpose::STANDARD};
use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::crop_imm;
use image::{DynamicImage, ImageReader, RgbaImage};

const KEY: &[u8] = b"3141592653589793";
const MAPPING_PREFIX: &str = "#v4|";
const JPEG_QUALITY: u8 = 90;

#[derive(Debug, PartialEq, Eq)]
struct Strip {
    destination_y: u32,
    height: u32,
}

pub(crate) fn unscramble(image: &[u8], drm_data: &str) -> Result<Vec<u8>, SourceError> {
    let strips = parse_mapping(drm_data)?;
    let source = decode(image)?;
    let result = assemble(&source, &strips);
    let rgb = DynamicImage::ImageRgba8(result).to_rgb8();
    let mut output = Vec::new();
    JpegEncoder::new_with_quality(&mut output, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgb8(rgb))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(output)
}

fn parse_mapping(drm_data: &str) -> Result<Vec<Strip>, SourceError> {
    let encoded = STANDARD
        .decode(drm_data)
        .map_err(|error| SourceError::Other(format!("invalid page data: {error}")))?;
    let plain: Vec<u8> = encoded
        .iter()
        .zip(KEY.iter().cycle())
        .map(|(byte, key)| byte ^ key)
        .collect();
    let mapping = String::from_utf8(plain)
        .map_err(|_error| SourceError::Other("Unsupported CuuTruyen page data".to_owned()))?;
    let Some(rest) = mapping.strip_prefix(MAPPING_PREFIX) else {
        return Err(SourceError::Other(
            "Unsupported CuuTruyen page data".to_owned(),
        ));
    };
    rest.split('|').map(parse_strip).collect()
}

fn parse_strip(strip: &str) -> Result<Strip, SourceError> {
    let (destination, height) = strip
        .split_once('-')
        .ok_or_else(|| SourceError::Other(format!("invalid strip {strip}")))?;
    Ok(Strip {
        destination_y: parse_offset(destination)?,
        height: parse_offset(height)?,
    })
}

fn parse_offset(value: &str) -> Result<u32, SourceError> {
    value
        .parse::<u32>()
        .map_err(|_error| SourceError::Other(format!("invalid strip value {value}")))
}

fn decode(image: &[u8]) -> Result<RgbaImage, SourceError> {
    let reader = ImageReader::new(Cursor::new(image))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let decoded = reader
        .decode()
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(decoded.to_rgba8())
}

fn assemble(source: &RgbaImage, strips: &[Strip]) -> RgbaImage {
    let mut result = RgbaImage::new(source.width(), source.height());
    let mut source_y = 0u32;
    for strip in strips {
        copy_strip(source, &mut result, strip, source_y);
        source_y = source_y.saturating_add(strip.height);
    }
    result
}

fn copy_strip(source: &RgbaImage, result: &mut RgbaImage, strip: &Strip, source_y: u32) {
    let rows = strip
        .height
        .min(source.height().saturating_sub(source_y))
        .min(result.height().saturating_sub(strip.destination_y));
    if rows == 0 {
        return;
    }
    let piece = crop_imm(source, 0, source_y, source.width(), rows).to_image();
    image::imageops::replace(result, &piece, 0, i64::from(strip.destination_y));
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    fn encode_mapping(mapping: &str) -> String {
        let masked: Vec<u8> = mapping
            .bytes()
            .zip(KEY.iter().cycle())
            .map(|(byte, key)| byte ^ key)
            .collect();
        STANDARD.encode(masked)
    }

    #[test]
    fn mapping_reads_destination_and_height_pairs() {
        let drm = encode_mapping("#v4|0-2|4-2");
        assert_eq!(
            parse_mapping(&drm).ok(),
            Some(vec![
                Strip {
                    destination_y: 0,
                    height: 2
                },
                Strip {
                    destination_y: 4,
                    height: 2
                },
            ])
        );
    }

    #[test]
    fn unknown_mapping_version_is_rejected() {
        let drm = encode_mapping("#v3|0-2");
        assert!(parse_mapping(&drm).is_err());
    }

    #[test]
    fn strips_move_source_rows_to_their_destination() {
        let mut source = RgbaImage::new(1, 4);
        for (y, shade) in [10u8, 20, 30, 40].into_iter().enumerate() {
            let y = u32::try_from(y).unwrap_or(0);
            source.put_pixel(0, y, Rgba([shade, shade, shade, 255]));
        }
        let strips = [
            Strip {
                destination_y: 2,
                height: 2,
            },
            Strip {
                destination_y: 0,
                height: 2,
            },
        ];
        let result = assemble(&source, &strips);
        assert_eq!(result.get_pixel(0, 0)[0], 30);
        assert_eq!(result.get_pixel(0, 1)[0], 40);
        assert_eq!(result.get_pixel(0, 2)[0], 10);
        assert_eq!(result.get_pixel(0, 3)[0], 20);
    }
}
