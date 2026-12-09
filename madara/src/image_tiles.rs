use std::sync::LazyLock;

use ext_common::Response;
use ext_common::api::{Page, SourceError};
use image::{RgbImage, codecs::jpeg::JpegEncoder};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tiles {
    block_width: u32,
    block_height: u32,
    matrix: Vec<[f64; 4]>,
}

static WIDTH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"width:\s*"?\s*\+?\s*(\d+)\s*\+?\s*"?px;"#).ok());
static HEIGHT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"height:\s*"?\s*\+?\s*(\d+)\s*\+?\s*"?px;"#).ok());
static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?-u:\w+)").ok());

pub(crate) fn tile_page(code: &str, index: usize) -> Result<Page, SourceError> {
    let code = unpack(code).ok_or_else(|| error("Invalid packed image script"))?;
    let dimension = |regex: Option<&Regex>| regex?.captures(&code)?.get(1)?.as_str().parse().ok();
    let block_width = dimension(WIDTH.as_ref()).ok_or_else(|| error("Missing tile width"))?;
    let block_height = dimension(HEIGHT.as_ref()).ok_or_else(|| error("Missing tile height"))?;
    let (_, matrix) = code
        .split_once('[')
        .ok_or_else(|| error("Missing tile positions"))?;
    let (matrix, _) = matrix
        .split_once("];")
        .ok_or_else(|| error("Invalid tile positions"))?;
    let matrix =
        serde_json::from_str(&format!("[{matrix}]")).map_err(|err| error(err.to_string()))?;
    let (_, image) = code
        .split_once("url(")
        .ok_or_else(|| error("Missing scrambled image URL"))?;
    let (image, _) = image
        .split_once(");")
        .ok_or_else(|| error("Invalid scrambled image URL"))?;
    let data = serde_json::to_string(&Tiles {
        block_width,
        block_height,
        matrix,
    })
    .map_err(|err| error(err.to_string()))?;
    Ok(Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(format!("{image}#{data}")),
    })
}

fn unpack(script: &str) -> Option<String> {
    let (_, packed) = script.split_once("}('")?;
    let (packed, _) = packed.split_once(".split('|'),0,{}))")?;
    let packed = packed.replace("\\'", "\"");
    let (data, tail) = packed.split_once("',")?;
    let (_, tail) = tail.split_once('\'')?;
    let (dictionary, _) = tail.split_once('\'')?;
    let dictionary: Vec<_> = dictionary.split('|').collect();
    Some(
        WORD.as_ref()?
            .replace_all(data, |entry: &regex::Captures<'_>| {
                let original = entry.get(0).map_or("", |m| m.as_str());
                radix62(original)
                    .and_then(|index| dictionary.get(index).copied())
                    .filter(|word| !word.is_empty())
                    .unwrap_or(original)
                    .to_owned()
            })
            .into_owned(),
    )
}

fn radix62(word: &str) -> Option<usize> {
    word.bytes().try_fold(0_usize, |index, byte| {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'z' => byte - b'a' + 10,
            b'A'..=b'Z' => byte - b'A' + 36,
            _ => return None,
        };
        index.checked_mul(62)?.checked_add(usize::from(digit))
    })
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "validated pixel coordinates mirror Kotlin's integer conversion"
)]
fn coordinate(position: f64) -> Option<u32> {
    (position >= 0.0 && position <= f64::from(u32::MAX)).then_some(position as u32)
}

fn rearrange(source: &RgbImage, tiles: &Tiles) -> RgbImage {
    let mut output = RgbImage::new(source.width(), source.height());
    for &[dest_x, dest_y, src_x, src_y] in &tiles.matrix {
        let [Some(dx), Some(dy), Some(sx), Some(sy)] =
            [dest_x, dest_y, src_x, src_y].map(coordinate)
        else {
            continue;
        };
        let width = tiles
            .block_width
            .min(source.width().saturating_sub(sx))
            .min(output.width().saturating_sub(dx));
        let height = tiles
            .block_height
            .min(source.height().saturating_sub(sy))
            .min(output.height().saturating_sub(dy));
        for y in 0..height {
            for x in 0..width {
                output.put_pixel(dx + x, dy + y, *source.get_pixel(sx + x, sy + y));
            }
        }
    }
    output
}

pub(crate) fn tiles_from_url(image: &str) -> Result<Option<(&str, Tiles)>, SourceError> {
    let Some((url, fragment)) = image.split_once('#') else {
        return Ok(None);
    };
    if fragment.is_empty() {
        return Ok(None);
    }
    let tiles = serde_json::from_str(fragment)
        .or_else(|_| {
            let fragment = url::form_urlencoded::parse(format!("tiles={fragment}").as_bytes())
                .next()
                .map_or_default(|(_, value)| value.into_owned());
            serde_json::from_str(&fragment)
        })
        .map_err(|err| error(err.to_string()))?;
    Ok(Some((url, tiles)))
}

pub(crate) fn descramble(mut response: Response, tiles: &Tiles) -> Result<Response, SourceError> {
    let source = image::load_from_memory(&response.body)
        .map_err(|err| error(err.to_string()))?
        .into_rgb8();
    let output = rearrange(&source, tiles);
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(&output)
        .map_err(|err| error(err.to_string()))?;
    response.body = bytes;
    response.headers.retain(|(key, _)| {
        !key.eq_ignore_ascii_case("content-type") && !key.eq_ignore_ascii_case("content-length")
    });
    response
        .headers
        .push(("content-type".to_owned(), "image/jpeg".to_owned()));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_coordinates_select_source_and_destination() {
        let source = RgbImage::from_vec(2, 1, vec![1, 2, 3, 4, 5, 6]).unwrap();
        let tiles = Tiles {
            block_width: 1,
            block_height: 1,
            matrix: vec![[0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]],
        };
        assert_eq!(
            rearrange(&source, &tiles).into_raw(),
            vec![4, 5, 6, 1, 2, 3]
        );
    }

    #[test]
    fn unpack_substitutes_only_dictionary_words() {
        assert_eq!(
            unpack("function(){ }('0 1 2',62,2,'hello|'.split('|'),0,{}))").as_deref(),
            Some("hello 1 2")
        );
    }
}
