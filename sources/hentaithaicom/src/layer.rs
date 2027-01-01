use std::io::Cursor;

use ext_common::api::{Fetched, SourceError};
use ext_common::{Net, Request};
use image::imageops::{FilterType, overlay, resize};
use image::{DynamicImage, ImageFormat};
use url::Url;

pub(crate) fn layered_image_url(base: &str, layer: Option<&str>) -> String {
    let Some(layer) = layer.filter(|s| !s.is_empty()) else {
        return base.to_owned();
    };
    match Url::parse(base) {
        Ok(mut url) => {
            url.set_fragment(Some(layer));
            url.into()
        }
        Err(_) => base.to_owned(),
    }
}

pub(crate) fn split_layered_url(raw: &str) -> Option<(String, String)> {
    let mut parsed = Url::parse(raw).ok()?;
    let frag = parsed.fragment()?.to_owned();
    let layer = Url::parse(&frag).ok()?;
    if !matches!(layer.scheme(), "http" | "https") {
        return None;
    }
    parsed.set_fragment(None);
    Some((parsed.into(), layer.into()))
}

pub(crate) fn composite_layers(
    base_bytes: &[u8],
    layer_bytes: &[u8],
) -> Result<Vec<u8>, SourceError> {
    let mut page = image::load_from_memory(base_bytes)
        .map_err(|error| SourceError::Other(format!("decode base image: {error}")))?
        .into_rgba8();
    let layer = image::load_from_memory(layer_bytes)
        .map_err(|error| SourceError::Other(format!("decode layer image: {error}")))?
        .into_rgba8();
    let resized;
    let overlay_img = if layer.dimensions() == page.dimensions() {
        &layer
    } else {
        resized = resize(&layer, page.width(), page.height(), FilterType::Triangle);
        &resized
    };
    overlay(&mut page, overlay_img, 0, 0);
    let mut encoded = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(page)
        .write_to(&mut encoded, ImageFormat::WebP)
        .map_err(|error| SourceError::Other(format!("encode composite image: {error}")))?;
    Ok(encoded.into_inner())
}

pub(crate) async fn fetch_layered_image(net: &Net, url: &str) -> Result<Fetched, SourceError> {
    let Some((base_url, layer_url)) = split_layered_url(url) else {
        return Ok(net.send(Request::get(url)).await?.success()?.into_fetched());
    };
    let base_response = net.send(Request::get(base_url)).await?.success()?;
    let layer_response = net.send(Request::get(layer_url)).await?.success()?;
    let body = composite_layers(&base_response.body, &layer_response.body)?;
    Ok(Fetched {
        content_type: "image/webp".to_owned(),
        body,
    })
}
