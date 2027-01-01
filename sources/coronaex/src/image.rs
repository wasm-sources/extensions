use base64::Engine as _;
use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImage, GenericImageView, ImageReader, RgbaImage};
use std::io::Cursor;

const JPEG_QUALITY: u8 = 90;

#[must_use]
pub(crate) fn drm_hash(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next()?;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == "drm_hash").then(|| percent_decode(value))
    })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push(high << 4 | low);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn descramble(data: &[u8], hash: &str) -> Result<Vec<u8>, SourceError> {
    let cleaned: String = hash
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let scramble = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .map_err(|error| SourceError::Other(format!("decode drm hash: {error}")))?;
    if scramble.len() < 2 {
        return Err(SourceError::Other("drm hash is too short".to_owned()));
    }
    let cols = usize::from(
        *scramble
            .first()
            .ok_or_else(|| SourceError::Other("invalid scramble index".to_owned()))?,
    );
    let rows = usize::from(
        *scramble
            .get(1)
            .ok_or_else(|| SourceError::Other("invalid scramble index".to_owned()))?,
    );
    let total = cols * rows;
    if total == 0 || scramble.len() < total + 2 {
        return Err(SourceError::Other("drm hash has no block order".to_owned()));
    }

    let source = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let unscrambled = unscramble(
        &source,
        scramble
            .get(2..)
            .ok_or_else(|| SourceError::Other("invalid scramble index".to_owned()))?,
        cols,
        rows,
    )?;

    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgba8(unscrambled).to_rgb8())
        .map_err(|error| SourceError::Other(format!("encode image: {error}")))?;
    Ok(out)
}

fn unscramble(
    source: &RgbaImage,
    order: &[u8],
    cols: usize,
    rows: usize,
) -> Result<RgbaImage, SourceError> {
    let width = source.width();
    let height = source.height();
    let cols_u32 = u32::try_from(cols).unwrap_or(u32::MAX);
    let rows_u32 = u32::try_from(rows).unwrap_or(u32::MAX);
    let block_width = (width - width % 8) / cols_u32;
    let block_height = (height - height % 8) / rows_u32;
    let area_width = block_width * cols_u32;
    let area_height = block_height * rows_u32;

    let mut result = RgbaImage::new(width, height);
    for (dst, &src) in order.iter().enumerate().take(cols * rows) {
        let src = usize::from(src);
        let src_x = u32::try_from(src % cols).unwrap_or(0) * block_width;
        let src_y = u32::try_from(src / cols).unwrap_or(0) * block_height;
        let dst_x = u32::try_from(dst % cols).unwrap_or(0) * block_width;
        let dst_y = u32::try_from(dst / cols).unwrap_or(0) * block_height;
        if block_width == 0 || block_height == 0 {
            continue;
        }
        let tile = source.view(src_x, src_y, block_width, block_height);
        result
            .copy_from(&*tile, dst_x, dst_y)
            .map_err(|error| SourceError::Other(format!("copy block: {error}")))?;
    }
    if area_width < width {
        let strip = source.view(area_width, 0, width - area_width, height);
        result
            .copy_from(&*strip, area_width, 0)
            .map_err(|error| SourceError::Other(format!("copy right strip: {error}")))?;
    }
    if area_height < height {
        let strip = source.view(0, area_height, area_width, height - area_height);
        result
            .copy_from(&*strip, 0, area_height)
            .map_err(|error| SourceError::Other(format!("copy bottom strip: {error}")))?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn drm_hash_is_read_from_the_query() {
        assert_eq!(
            drm_hash("https://cdn/x.jpg?drm_hash=BAQIBQAC&Expires=1").as_deref(),
            Some("BAQIBQAC")
        );
        assert_eq!(
            drm_hash("https://cdn/x.jpg?drm_hash=A%2BB").as_deref(),
            Some("A+B")
        );
        assert_eq!(drm_hash("https://cdn/x.jpg"), None);
    }

    #[test]
    fn blocks_are_swapped_in_the_order_the_hash_gives() {
        let mut source = RgbaImage::new(8, 8);
        for (x, _y, pixel) in source.enumerate_pixels_mut() {
            *pixel = if x < 4 {
                Rgba([1, 0, 0, 255])
            } else {
                Rgba([2, 0, 0, 255])
            };
        }
        let result = unscramble(&source, &[1, 0], 2, 1).unwrap();
        assert_eq!(*result.get_pixel(0, 0), Rgba([2, 0, 0, 255]));
        assert_eq!(*result.get_pixel(7, 0), Rgba([1, 0, 0, 255]));
    }
}
