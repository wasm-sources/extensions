use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImageView, ImageReader, RgbaImage};

const TA: u64 = 2_463_534_242;
const VO: u64 = 2_654_435_769;
const BO: u64 = 2_246_822_507;
const JPEG_QUALITY: u8 = 90;

fn ft(value: u64) -> u64 {
    value & 0xFFFF_FFFF
}

struct XorShift {
    state: u64,
}

impl XorShift {
    fn new(seed: u64) -> Self {
        let state = ft(seed);
        Self {
            state: if state != 0 { state } else { TA },
        }
    }

    fn next(&mut self) -> u64 {
        self.state = ft(self.state ^ ft(self.state << 13));
        self.state = ft(self.state ^ (self.state >> 17));
        self.state = ft(self.state ^ ft(self.state << 5));
        self.state
    }
}

#[derive(Clone, Copy)]
struct Slice {
    offset: usize,
    length: usize,
}

fn shuffle(length: usize, seed: u64) -> Vec<usize> {
    let mut values: Vec<usize> = (0..length.max(1)).collect();
    let mut rng = XorShift::new(seed);
    for index in (1..values.len()).rev() {
        let modulo = u64::try_from(index + 1).unwrap_or(u64::MAX);
        let target = usize::try_from(rng.next() % modulo).unwrap_or(0);
        values.swap(index, target);
    }
    values
}

fn create_slices(total: usize, pieces: usize) -> Vec<Slice> {
    let total = total.max(1);
    let count = pieces.max(1).min(total);
    (0..count)
        .map(|index| {
            let offset = (index * total) / count;
            let end = ((index + 1) * total) / count;
            Slice {
                offset,
                length: (end - offset).max(1),
            }
        })
        .collect()
}

fn map_slices(slices: &[Slice], indices: &[usize]) -> Vec<Slice> {
    let mut offset = 0;
    indices
        .iter()
        .map(|&index| {
            let length = slices.get(index).map_or(1, |slice| slice.length);
            let slice = Slice { offset, length };
            offset += length;
            slice
        })
        .collect()
}

#[expect(
    clippy::indexing_slicing,
    reason = "Row and column permutations are built from the same grid dimensions as the mapped coordinates"
)]
pub(crate) fn descramble(bytes: &[u8], grid: u32, seed: i64) -> Vec<u8> {
    let Ok(reader) = ImageReader::new(Cursor::new(bytes)).with_guessed_format() else {
        return Vec::new();
    };
    let Ok(image) = reader.decode() else {
        return Vec::new();
    };
    let source = image.to_rgba8();
    let (width, height) = source.dimensions();
    let Ok(level) = usize::try_from(grid) else {
        return Vec::new();
    };
    let level = level
        .max(1)
        .min(usize::try_from(width.min(height)).unwrap_or(1));
    let horizontal = create_slices(usize::try_from(width).unwrap_or(1), level);
    let vertical = create_slices(usize::try_from(height).unwrap_or(1), level);
    let seed = u64::try_from(seed).unwrap_or(0);
    let column_order = shuffle(level, nonzero(ft(seed) ^ ft(BO)));
    let row_order = shuffle(level, nonzero(ft(seed) ^ ft(VO)));
    let mapped_columns = map_slices(&horizontal, &column_order);
    let mapped_rows = map_slices(&vertical, &row_order);
    let mut output = RgbaImage::new(width, height);
    for row in 0..level {
        let source_row = mapped_rows[row];
        let target_row = vertical[row_order[row]];
        for column in 0..level {
            let source_column = mapped_columns[column];
            let target_column = horizontal[column_order[column]];
            let source_x = u32::try_from(source_column.offset).unwrap_or(u32::MAX);
            let source_y = u32::try_from(source_row.offset).unwrap_or(u32::MAX);
            let source_width = u32::try_from(source_column.length).unwrap_or(u32::MAX);
            let source_height = u32::try_from(source_row.length).unwrap_or(u32::MAX);
            let target_x = i64::try_from(target_column.offset).unwrap_or(i64::MAX);
            let target_y = i64::try_from(target_row.offset).unwrap_or(i64::MAX);
            let tile = source
                .view(source_x, source_y, source_width, source_height)
                .to_image();
            image::imageops::replace(&mut output, &tile, target_x, target_y);
        }
    }
    let mut encoded = Vec::new();
    let mut jpeg = JpegEncoder::new_with_quality(&mut encoded, JPEG_QUALITY);
    if jpeg
        .encode_image(&image::DynamicImage::ImageRgba8(output).to_rgb8())
        .is_err()
    {
        return Vec::new();
    }
    encoded
}

fn nonzero(value: u64) -> u64 {
    if value != 0 { value } else { TA }
}

pub(crate) fn clean_url(raw: &str) -> Result<String, SourceError> {
    let mut url = url::Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))?;
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "scramble_grid" && key != "scramble_seed")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !pairs.is_empty() {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(&key, &value);
        }
    }
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_cover_the_whole_range() {
        let slices = create_slices(100, 10);
        assert_eq!(slices.len(), 10);
        assert_eq!(slices.first().unwrap().offset, 0);
        assert_eq!(
            slices.get(9).unwrap().offset + slices.get(9).unwrap().length,
            100
        );
        for pair in slices.windows(2) {
            assert_eq!(
                pair.first().unwrap().offset + pair.first().unwrap().length,
                pair.get(1).unwrap().offset
            );
        }
    }

    #[test]
    fn shuffle_is_a_permutation_seeded_by_the_value() {
        let a = shuffle(10, 12345);
        let b = shuffle(10, 12345);
        let c = shuffle(10, 12346);
        assert_eq!(a, b);
        assert_ne!(a, c);
        let mut sorted = a;
        sorted.sort_unstable();
        assert_eq!(sorted, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn clean_url_removes_only_the_scramble_parameters() {
        assert_eq!(
            clean_url("https://img.example/a.webp?x=1&scramble_grid=10&scramble_seed=7").unwrap(),
            "https://img.example/a.webp?x=1"
        );
        assert_eq!(
            clean_url("https://img.example/a.webp").unwrap(),
            "https://img.example/a.webp"
        );
    }
}
