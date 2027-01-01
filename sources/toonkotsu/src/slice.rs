use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{FilterType, overlay, resize};
use image::{DynamicImage, RgbaImage};
use roxmltree::{Document, Node};

pub(crate) fn is_sliced_svg(content_type: &str, url: &str) -> bool {
    let is_svg = content_type.to_ascii_lowercase().contains("svg+xml");
    if !is_svg {
        return false;
    }
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| {
            parsed
                .path_segments()
                .and_then(|mut s| s.nth(1))
                .map(str::to_owned)
        })
        .is_some_and(|seg| seg == "page")
}

pub(crate) fn stitch_svg(svg_bytes: &[u8]) -> Result<Vec<u8>, SourceError> {
    stitch_inner(svg_bytes)
        .map_err(|_error| SourceError::Other("Couldn't read this page".to_owned()))
}

fn stitch_inner(svg_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let xml = std::str::from_utf8(svg_bytes).map_err(|error| error.to_string())?;
    let doc = Document::parse(xml).map_err(|error| error.to_string())?;
    let svg = doc
        .descendants()
        .find(|node| node.has_tag_name("svg"))
        .ok_or_else(|| "missing svg root".to_owned())?;

    let width = attr_u32(svg, "width")?;
    let height = attr_u32(svg, "height")?;
    if width == 0 || height == 0 {
        return Err("empty svg dimensions".to_owned());
    }

    let mut copies: HashMap<&str, Vec<f32>> = HashMap::new();
    for node in svg.descendants().filter(|node| node.has_tag_name("use")) {
        if let Some(href) = attr_href(node) {
            let id = href.strip_prefix('#').unwrap_or(href);
            let offset_y = attr_f32(node, "y").unwrap_or(0.0);
            copies.entry(id).or_default().push(offset_y);
        }
    }

    let mut canvas = RgbaImage::new(width, height);
    for node in svg.descendants().filter(|node| node.has_tag_name("image")) {
        let href = attr_href(node).ok_or_else(|| "missing image href".to_owned())?;
        let (_, b64) = href
            .split_once("base64,")
            .ok_or_else(|| "missing base64 data".to_owned())?;
        let cleaned: String = b64.chars().filter(|ch| !ch.is_whitespace()).collect();
        let decoded = STANDARD
            .decode(cleaned)
            .map_err(|error| error.to_string())?;
        let slice = image::load_from_memory(&decoded)
            .map_err(|error| error.to_string())?
            .to_rgba8();

        let dst_w = attr_u32(node, "width")?;
        let dst_h = attr_u32(node, "height")?;
        let prepared = if slice.width() == dst_w && slice.height() == dst_h {
            slice
        } else if dst_w > 0 && dst_h > 0 {
            resize(&slice, dst_w, dst_h, FilterType::Triangle)
        } else {
            continue;
        };

        let x = attr_f32(node, "x")?;
        let y = attr_f32(node, "y")?;
        if let Some(id) = node.attribute("id")
            && let Some(offsets) = copies.get(id)
        {
            for &offset_y in offsets {
                draw_at(&mut canvas, &prepared, x, y + offset_y);
            }
        }
        draw_at(&mut canvas, &prepared, x, y);
    }

    let rgb = DynamicImage::ImageRgba8(canvas).to_rgb8();
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, 95);
    encoder
        .encode_image(&rgb)
        .map_err(|error| error.to_string())?;
    Ok(out)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "canvas coordinates are rounded pixel positions"
)]
fn draw_at(canvas: &mut RgbaImage, slice: &RgbaImage, x: f32, y: f32) {
    overlay(canvas, slice, x.round() as i64, y.round() as i64);
}

fn attr_href<'a>(node: Node<'a, 'a>) -> Option<&'a str> {
    node.attributes()
        .find(|attr| attr.name() == "href")
        .map(|attr| attr.value())
}

fn attr_f32(node: Node<'_, '_>, name: &str) -> Result<f32, String> {
    node.attribute(name)
        .ok_or_else(|| format!("missing {name}"))?
        .trim()
        .parse::<f32>()
        .map_err(|error| error.to_string())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to non-negative finite pixel dimensions"
)]
fn attr_u32(node: Node<'_, '_>, name: &str) -> Result<u32, String> {
    let val = attr_f32(node, name)?;
    if !val.is_finite() || val < 0.0 {
        return Err(format!("invalid dimension {name}"));
    }
    Ok(val as u32)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgba};

    use super::*;

    fn encode_solid_png(width: u32, height: u32, color: Rgba<u8>) -> String {
        let img = RgbaImage::from_pixel(width, height, color);
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).unwrap();
        STANDARD.encode(buf.into_inner())
    }

    #[test]
    fn stitches_svg_slices_and_copies_into_jpeg() {
        let red = encode_solid_png(4, 4, Rgba([255, 0, 0, 255]));
        let blue = encode_solid_png(4, 4, Rgba([0, 0, 255, 255]));
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="12">
                <image id="s1" x="0" y="0" width="4" height="4" href="data:image/png;base64,{red}" />
                <use href="#s1" y="4" />
                <image id="s2" x="0" y="8" width="4" height="4" href="data:image/png;base64,{blue}" />
            </svg>"##
        );
        let jpeg = stitch_svg(svg.as_bytes()).unwrap();
        let decoded = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (4, 12));
        assert!(decoded.get_pixel(2, 2)[0] > 200);
        assert!(decoded.get_pixel(2, 6)[0] > 200);
        assert!(decoded.get_pixel(2, 10)[2] > 200);
    }

    #[test]
    fn detects_sliced_page_svg_only_on_page_endpoint() {
        assert!(is_sliced_svg(
            "image/svg+xml; charset=utf-8",
            "https://toonkotsu.com/api/page/abc/data/0"
        ));
        assert!(!is_sliced_svg(
            "image/webp",
            "https://toonkotsu.com/api/page/abc/data/0"
        ));
        assert!(!is_sliced_svg(
            "image/svg+xml",
            "https://toonkotsu.com/api/cover/abc/ed.webp"
        ));
    }
}
