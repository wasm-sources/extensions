use aes_gcm::{Aes256Gcm, KeyInit as _, Nonce, aead::Aead};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ext_common::{
    Net, Request,
    api::{Fetched, SourceError},
};
use hmac::{Hmac, KeyInit as _, Mac};
use image::{RgbImage, codecs::jpeg::JpegEncoder, imageops};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use url::Url;

#[derive(Serialize, Deserialize)]
struct Layout {
    width: u32,
    height: u32,
    parts: Vec<Part>,
}

#[derive(Serialize, Deserialize)]
struct Part {
    url: String,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

fn invalid() -> SourceError {
    SourceError::Other("Invalid page layout".into())
}

fn decode(value: &Value) -> Result<Vec<u8>, SourceError> {
    STANDARD
        .decode(value.as_str().ok_or_else(invalid)?)
        .map_err(|_error| invalid())
}

pub(super) async fn layout_key(
    net: &Net,
    base: &str,
    chapter: &str,
    referer: &str,
) -> Result<Vec<u8>, SourceError> {
    let response = net
        .send(
            Request::get(format!("{base}/api/fragments/{chapter}/key")).header("Referer", referer),
        )
        .await?
        .success()?;
    let data: Value = serde_json::from_str(&response.text()).map_err(|_error| invalid())?;
    decode(data.pointer("/key").unwrap_or(&serde_json::Value::Null))
}

fn number(v: &Value) -> Result<u32, SourceError> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(invalid)
}

pub(super) fn layout_url(base: &str, page: &Value, key: &[u8]) -> Result<String, SourceError> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_error| invalid())?;
    mac.update(page["id"].as_str().ok_or_else(invalid)?.as_bytes());
    let cipher =
        Aes256Gcm::new_from_slice(&mac.finalize().into_bytes()).map_err(|_error| invalid())?;
    let iv: [u8; 12] = decode(&page["fragmentMapIv"])?
        .try_into()
        .map_err(|_error| invalid())?;
    let bytes = cipher
        .decrypt(&Nonce::from(iv), decode(&page["fragmentMap"])?.as_slice())
        .map_err(|_error| invalid())?;
    let map: Value = serde_json::from_slice(&bytes).map_err(|_error| invalid())?;
    let base = Url::parse(base).map_err(|_error| invalid())?;
    let images = page["fragments"].as_array().ok_or_else(invalid)?;
    let mut parts = Vec::new();
    for rect in map
        .pointer("/fragments")
        .unwrap_or(&serde_json::Value::Null)
        .as_array()
        .ok_or_else(invalid)?
    {
        let image = images
            .iter()
            .find(|v| v["fragmentIndex"] == rect["idx"])
            .ok_or_else(invalid)?;
        let url = base
            .join(image["imageUrl"].as_str().ok_or_else(invalid)?)
            .map_err(|_error| invalid())?;
        parts.push(Part {
            url: url.into(),
            x: number(&rect["x"])?,
            y: number(&rect["y"])?,
            width: number(&rect["w"])?,
            height: number(&rect["h"])?,
        });
    }
    let layout = Layout {
        width: number(map.pointer("/w").unwrap_or(&serde_json::Value::Null))?,
        height: number(map.pointer("/h").unwrap_or(&serde_json::Value::Null))?,
        parts,
    };
    let first = &layout.parts.first().ok_or_else(invalid)?.url;
    Ok(format!(
        "{first}#{}",
        serde_json::to_string(&layout).map_err(|_error| invalid())?
    ))
}

fn valid_size(width: u32, height: u32) -> bool {
    matches!(width.checked_mul(height), Some(1..=32_000_000))
}

pub(super) async fn assemble(net: &Net, url: &str) -> Result<Fetched, SourceError> {
    let (first, json) = url.split_once('#').ok_or_else(invalid)?;
    let layout: Layout = serde_json::from_str(json).map_err(|_error| invalid())?;
    let origin = Url::parse(first).map_err(|_error| invalid())?.origin();
    if !valid_size(layout.width, layout.height)
        || layout.parts.first().is_none_or(|p| p.url != first)
    {
        return Err(invalid());
    }
    let mut canvas = RgbImage::new(layout.width, layout.height);
    for part in layout.parts {
        let width = part.width.saturating_add(1);
        let height = part.height.saturating_add(1);
        if !valid_size(width, height)
            || Url::parse(&part.url).map_err(|_error| invalid())?.origin() != origin
        {
            return Err(invalid());
        }
        let response = net.send(Request::get(part.url)).await?.success()?;
        let image = image::load_from_memory(&response.body)
            .map_err(|_error| invalid())?
            .into_rgb8();
        let tile = imageops::resize(&image, width, height, imageops::FilterType::Nearest);
        imageops::replace(&mut canvas, &tile, i64::from(part.x), i64::from(part.y));
    }
    let mut body = Vec::new();
    JpegEncoder::new_with_quality(&mut body, 90)
        .encode_image(&canvas)
        .map_err(|_error| invalid())?;
    Ok(Fetched {
        content_type: "image/jpeg".into(),
        body,
    })
}

#[test]
fn rejects_invalid_dimensions() {
    assert!(!valid_size(0, 100));
    assert!(!valid_size(u32::MAX, 2));
    assert!(valid_size(800, 1640));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ext_common::{Response, api::Http};
    use std::sync::Arc;

    struct Tiles;

    #[async_trait::async_trait]
    impl Http for Tiles {
        async fn send(&self, request: Request) -> Result<Response, SourceError> {
            let value = match request.url.as_str() {
                "https://example.org/left" => 255,
                "https://example.org/right" => 0,
                _ => return Err(invalid()),
            };
            let mut body = std::io::Cursor::new(Vec::new());
            RgbImage::from_pixel(1, 1, image::Rgb([value; 3]))
                .write_to(&mut body, image::ImageFormat::Png)
                .unwrap();
            Ok(Response {
                code: 200,
                url: request.url,
                headers: vec![],
                body: body.into_inner(),
            })
        }
    }

    #[tokio::test]
    async fn fills_single_pixel_gaps_and_clips_edges() {
        let layout = Layout {
            width: 32,
            height: 16,
            parts: vec![
                Part {
                    url: "https://example.org/left".into(),
                    x: 0,
                    y: 0,
                    width: 15,
                    height: 15,
                },
                Part {
                    url: "https://example.org/right".into(),
                    x: 16,
                    y: 0,
                    width: 16,
                    height: 16,
                },
            ],
        };
        let url = format!(
            "{}#{}",
            layout.parts.first().unwrap().url,
            serde_json::to_string(&layout).unwrap()
        );
        let result = assemble(&Net::Host(Arc::new(Tiles)), &url).await.unwrap();
        assert_eq!(result.content_type, "image/jpeg");
        let image = image::load_from_memory(&result.body).unwrap().to_rgb8();
        assert_eq!(image.dimensions(), (32, 16));
        assert!(image.get_pixel(15, 15)[0] > 245);
        assert!(image.get_pixel(16, 15)[0] < 10);
    }
}
