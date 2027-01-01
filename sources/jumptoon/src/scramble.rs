use std::io::Cursor;

use ext_common::api::SourceError;
use image::codecs::webp::WebPEncoder;
use image::{GenericImage, GenericImageView, ImageReader, RgbaImage};

struct Algorithm {
    split: u32,
    padding: u32,
    blank: u32,
}

impl Algorithm {
    fn cell(&self) -> u32 {
        self.split + self.blank + 2 * self.padding
    }
}

fn algorithm(name: &str) -> Option<Algorithm> {
    match name {
        "V1" => Some(Algorithm {
            split: 12,
            padding: 3,
            blank: 3,
        }),
        "V2" => Some(Algorithm {
            split: 20,
            padding: 15,
            blank: 1,
        }),
        _ => None,
    }
}

pub(crate) fn parse_fragment(fragment: &str) -> Option<(String, i64, u32)> {
    let mut parts = fragment.splitn(3, ':');
    let algorithm = parts.next()?.to_owned();
    let seed = parts.next()?.parse::<i64>().ok()?;
    let width = parts.next()?.parse::<u32>().ok()?;
    Some((algorithm, seed, width))
}

pub(crate) fn unscramble(
    bytes: &[u8],
    algorithm_name: &str,
    seed: i64,
    page_width: u32,
) -> Result<Vec<u8>, SourceError> {
    let algorithm = algorithm(algorithm_name)
        .ok_or_else(|| SourceError::Other(format!("unknown algorithm {algorithm_name}")))?;
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| SourceError::Other(format!("guess image format: {error}")))?;
    let image = reader
        .decode()
        .map_err(|error| SourceError::Other(format!("decode image: {error}")))?
        .to_rgba8();
    let unscrambled = unscramble_rgba(&image, &algorithm, seed, page_width)?;
    let (width, height) = unscrambled.dimensions();
    let mut out = Vec::new();
    WebPEncoder::new_lossless(&mut out)
        .encode(
            unscrambled.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| SourceError::Other(format!("encode webp: {error}")))?;
    Ok(out)
}

fn unscramble_rgba(
    image: &RgbaImage,
    algorithm: &Algorithm,
    seed: i64,
    page_width: u32,
) -> Result<RgbaImage, SourceError> {
    let height = image.height();
    let columns = image.width() / algorithm.cell();
    let remainder = page_width % algorithm.split;
    let source = order_columns(columns, seed, remainder);

    let out_width = columns * algorithm.split + remainder;
    let mut result = RgbaImage::new(out_width, height);
    for dest_index in 0..=columns {
        let width = if dest_index < columns {
            algorithm.split
        } else {
            remainder
        };
        if width == 0 {
            continue;
        }
        let column = if dest_index < columns {
            source
                .get(usize::try_from(dest_index).unwrap_or_default())
                .copied()
                .unwrap_or_default()
        } else {
            columns
        };
        let src_x = column * algorithm.cell() + algorithm.padding;
        let dst_x = dest_index * algorithm.split;
        if src_x + width > image.width() {
            continue;
        }
        let tile = image.view(src_x, 0, width, height);
        result
            .copy_from(&*tile, dst_x, 0)
            .map_err(|error| SourceError::Other(format!("copy tile: {error}")))?;
    }
    Ok(result)
}

fn order_columns(columns: u32, seed: i64, remainder: u32) -> Vec<u32> {
    let count = usize::try_from(columns).unwrap_or_default();
    let mut order: Vec<u32> = (0..columns).collect();
    let mut state = u64::from_ne_bytes(seed.to_ne_bytes());
    let start = if remainder != 0 {
        columns.saturating_sub(1)
    } else {
        columns
    };
    let mut index = start;
    while index >= 2 {
        state = 1_664_525u64.wrapping_mul(state).wrapping_add(1_013_904_223) & 0xFFFF_FFFF;
        let j = u32::try_from(state % u64::from(index)).unwrap_or_default();
        let a = usize::try_from(j).unwrap_or_default();
        let b = usize::try_from(index - 1).unwrap_or_default();
        if a < count && b < count {
            order.swap(a, b);
        }
        index -= 1;
    }
    let mut source = vec![0u32; count];
    for (position, value) in order.iter().enumerate() {
        if let Some(slot) = source.get_mut(usize::try_from(*value).unwrap_or_default()) {
            *slot = u32::try_from(position).unwrap_or_default();
        }
    }
    source
}

#[must_use]
pub(crate) fn seed_of(series_id: &str, number: &str) -> i64 {
    format!("{series_id}:{number}")
        .chars()
        .map(|ch| i64::from(u32::from(ch)))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_sum_the_code_points() {
        assert_eq!(seed_of("AB", "12"), 288);
    }

    #[test]
    fn parses_the_scramble_fragment() {
        assert_eq!(
            parse_fragment("V2:583:760"),
            Some(("V2".to_owned(), 583, 760))
        );
        assert_eq!(parse_fragment("nonsense"), None);
    }

    #[test]
    fn column_order_is_a_permutation() {
        let order = order_columns(10, 583, 0);
        let mut sorted = order;
        sorted.sort_unstable();
        assert_eq!(sorted, (0..10).collect::<Vec<u32>>());
    }
}
