use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, RgbaImage};

pub(crate) const PUZZLE_FRAGMENT: &str = "puzzle";
const CELL: u32 = 50;

fn digit_sum(name: &str) -> u32 {
    name.chars().filter_map(|ch| ch.to_digit(10)).sum::<u32>()
}

fn shift_rows(cells: &[Vec<(u32, u32)>]) -> Vec<Vec<(u32, u32)>> {
    cells
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let size = row.len();
            let mut shifted = vec![(0, 0); size];
            if size == 0 {
                return shifted;
            }
            let offset = u32::try_from(index).unwrap_or(0) + 1;
            let step = if index % 2 == 0 {
                -(i64::from(offset))
            } else {
                i64::from(offset)
            };
            for (position, cell) in row.iter().enumerate() {
                let target = (i64::try_from(position).unwrap_or(0) + step)
                    .rem_euclid(i64::try_from(size).unwrap_or(1));
                if let Ok(target) = usize::try_from(target)
                    && let Some(dest) = shifted.get_mut(target)
                {
                    *dest = *cell;
                }
            }
            shifted
        })
        .collect()
}

fn transpose(cells: &[Vec<(u32, u32)>]) -> Vec<Vec<(u32, u32)>> {
    let Some(width) = cells.first().map(Vec::len) else {
        return Vec::new();
    };
    (0..width)
        .map(|x| cells.iter().filter_map(|row| row.get(x).copied()).collect())
        .collect()
}

fn shift_columns(cells: &[Vec<(u32, u32)>]) -> Vec<Vec<(u32, u32)>> {
    transpose(&shift_rows(&transpose(cells)))
}

fn unscramble(image: &RgbaImage, file_name: &str) -> RgbaImage {
    let columns = image.width() / CELL;
    let rows = image.height() / CELL;
    let cells: Vec<Vec<(u32, u32)>> = (0..rows)
        .map(|y| (0..columns).map(|x| (x, y)).collect())
        .collect();
    let rows_first = digit_sum(file_name) % 2 == 1;
    let sources = if rows_first {
        shift_columns(&shift_rows(&cells))
    } else {
        shift_rows(&shift_columns(&cells))
    };
    let mut result = image.clone();
    for (y, row) in sources.iter().enumerate() {
        for (x, (source_x, source_y)) in row.iter().enumerate() {
            let Ok(x) = u32::try_from(x) else { continue };
            let Ok(y) = u32::try_from(y) else { continue };
            let block = image.view(*source_x * CELL, *source_y * CELL, CELL, CELL);
            for (dx, dy, pixel) in block.pixels() {
                result.put_pixel(x * CELL + dx, y * CELL + dy, pixel);
            }
        }
    }
    result
}

pub(crate) fn decode_and_unscramble(bytes: &[u8], file_name: &str) -> Result<Vec<u8>, SourceError> {
    let image =
        image::load_from_memory(bytes).map_err(|error| SourceError::Other(error.to_string()))?;
    let unscrambled = unscramble(&image.to_rgba8(), file_name);
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, 90);
    encoder
        .encode_image(&DynamicImage::ImageRgba8(unscrambled))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(out)
}

pub(crate) fn file_name(url: &str) -> String {
    url.split('#')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn is_puzzle(url: &str) -> bool {
    url.split_once('#')
        .is_some_and(|(_, fragment)| fragment == PUZZLE_FRAGMENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_puzzle_fragment() {
        assert!(is_puzzle("https://web.mangahot.jp/app_img/a/1.jpg#puzzle"));
        assert!(!is_puzzle("https://web.mangahot.jp/app_img/a/1.jpg"));
        assert_eq!(
            file_name("https://web.mangahot.jp/app_img/a/1-2.jpg#puzzle"),
            "1-2.jpg"
        );
        assert_eq!(digit_sum("1-2.jpg"), 3);
    }

    #[test]
    fn shifts_each_row_by_its_index() {
        let cells = vec![vec![(0, 0), (1, 0), (2, 0)], vec![(0, 1), (1, 1), (2, 1)]];
        let shifted = shift_rows(&cells);
        assert_eq!(*shifted.first().unwrap(), vec![(1, 0), (2, 0), (0, 0)]);
        assert_eq!(*shifted.get(1).unwrap(), vec![(1, 1), (2, 1), (0, 1)]);
    }

    #[test]
    fn unscrambles_a_solid_image_without_panicking() {
        let image = RgbaImage::from_pixel(120, 60, image::Rgba([1, 2, 3, 255]));
        let result = unscramble(&image, "1.jpg");
        assert_eq!(result.dimensions(), (120, 60));
    }
}
