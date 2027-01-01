use std::io::Cursor;

use ext_common::api::SourceError;
use image::{GenericImage, GenericImageView, ImageFormat, RgbaImage};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScrambleKey {
    pub cols: u32,
    pub rows: u32,
    pub order: Vec<usize>,
}

impl ScrambleKey {
    #[must_use]
    pub(crate) fn parse(data: &str) -> Option<Self> {
        let (dims, rest) = data.split_once(':')?;
        let (cols_s, rows_s) = dims.split_once('x')?;
        let cols: u32 = cols_s.parse().ok()?;
        let rows: u32 = rows_s.parse().ok()?;
        if cols == 0 || rows == 0 {
            return None;
        }
        let order: Vec<usize> = rest
            .split(',')
            .map(|part| part.parse::<usize>().ok())
            .collect::<Option<Vec<_>>>()?;
        let expected = usize::try_from(cols.checked_mul(rows)?).ok()?;
        if order.len() != expected {
            return None;
        }
        Some(Self { cols, rows, order })
    }
}

pub(crate) fn unscramble_image(
    bytes: &[u8],
    key: &ScrambleKey,
) -> Result<(Vec<u8>, String), SourceError> {
    let img = image::load_from_memory(bytes)
        .map_err(|_error| SourceError::Other("Gagal membaca gambar".to_owned()))?;
    let tile_w = img.width() / key.cols;
    let tile_h = img.height() / key.rows;
    if tile_w == 0 || tile_h == 0 {
        return Err(SourceError::Other("Gagal membaca gambar".to_owned()));
    }
    let mut out = RgbaImage::new(tile_w * key.cols, tile_h * key.rows);
    for (from, &to) in key.order.iter().enumerate() {
        let from_u32 = u32::try_from(from).unwrap_or(0);
        let to_u32 = u32::try_from(to).unwrap_or(0);
        let sx = (from_u32 % key.cols) * tile_w;
        let sy = (from_u32 / key.cols) * tile_h;
        let dx = (to_u32 % key.cols) * tile_w;
        let dy = (to_u32 / key.cols) * tile_h;
        let tile = img.view(sx, sy, tile_w, tile_h);
        out.copy_from(&*tile, dx, dy)
            .map_err(|e| SourceError::Other(format!("tile copy failed: {e}")))?;
    }
    let mut encoded = Vec::new();
    out.write_to(&mut Cursor::new(&mut encoded), ImageFormat::Png)
        .map_err(|e| SourceError::Other(format!("image encode failed: {e}")))?;
    Ok((encoded, "image/png".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scramble_key() {
        let key = ScrambleKey::parse("2x2:3,1,0,2").unwrap();
        assert_eq!(key.cols, 2);
        assert_eq!(key.rows, 2);
        assert_eq!(key.order, vec![3, 1, 0, 2]);
        assert!(ScrambleKey::parse("2x2:1,0").is_none());
        assert!(ScrambleKey::parse("0x2:0").is_none());
    }
}
