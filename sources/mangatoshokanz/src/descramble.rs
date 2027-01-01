use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImage, GenericImageView, ImageReader, RgbaImage};

const JPEG_QUALITY: u8 = 90;

pub(crate) struct Descriptor {
    pub width: u32,
    pub height: u32,
    pub crops: Vec<Crop>,
}

pub(crate) struct Crop {
    pub x: u32,
    pub y: u32,
    pub x2: u32,
    pub y2: u32,
    pub w: u32,
    pub h: u32,
}

pub(crate) fn parse_descriptor(fragment: &str) -> Option<Descriptor> {
    let mut parts = fragment.split(';');
    let mut size = parts.next()?.split(',').map(str::parse::<u32>);
    let width = size.next()?.ok()?;
    let height = size.next()?.ok()?;
    let mut crops = Vec::new();
    for part in parts {
        let mut values = part.split(',').map(str::parse::<u32>);
        crops.push(Crop {
            x: values.next()?.ok()?,
            y: values.next()?.ok()?,
            x2: values.next()?.ok()?,
            y2: values.next()?.ok()?,
            w: values.next()?.ok()?,
            h: values.next()?.ok()?,
        });
    }
    Some(Descriptor {
        width,
        height,
        crops,
    })
}

pub(crate) fn descramble_jpeg(
    body: &[u8],
    descriptor: &Descriptor,
) -> Result<Vec<u8>, SourceError> {
    let image = ImageReader::new(Cursor::new(body))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let mut result = RgbaImage::new(descriptor.width, descriptor.height);
    for crop in &descriptor.crops {
        let tile = image.view(crop.x2, crop.y2, crop.w, crop.h);
        result
            .copy_from(&*tile, crop.x, crop.y)
            .map_err(|error| SourceError::Other(format!("copy tile: {error}")))?;
    }
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    encoder
        .encode_image(&image::DynamicImage::ImageRgba8(result).to_rgb8())
        .map_err(|error| SourceError::Other(format!("encode jpeg: {error}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_are_read_from_the_url_fragment() {
        let descriptor = parse_descriptor("4,2;0,0,2,0,2,2;2,0,0,0,2,2").unwrap();
        assert_eq!(descriptor.width, 4);
        assert_eq!(descriptor.height, 2);
        assert_eq!(descriptor.crops.len(), 2);
        assert_eq!(descriptor.crops.first().unwrap().x2, 2);
        assert_eq!(descriptor.crops.get(1).unwrap().x, 2);
        assert!(parse_descriptor("827,1170").unwrap().crops.is_empty());
        assert!(parse_descriptor("nonsense").is_none());
        assert!(parse_descriptor("4,2;1,2").is_none());
    }
}
