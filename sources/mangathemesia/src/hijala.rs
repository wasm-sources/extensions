use std::io::Cursor;

use ext_common::api::{Fetched, Page, Request, SourceError};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageReader, RgbaImage};
use scraper::Html;
use url::Url;

use crate::html::{error, first};
use crate::{MangaThemesia, query_component};

const SCRAMBLED_HOST: &str = "127.0.0.1";
const JPEG_QUALITY: u8 = 90;

pub(crate) fn paired_pages(
    doc: &Html,
    location: &Url,
    pages: Vec<Page>,
) -> Result<Vec<Page>, SourceError> {
    if first(doc.root_element(), "#chapter-pages-js-before")?.is_none() {
        return Ok(pages);
    }
    let images: Vec<Option<String>> = pages.into_iter().map(|page| page.image_url).collect();
    images
        .chunks(2)
        .filter(|chunk| chunk.len() == 2)
        .enumerate()
        .map(|(index, chunk)| {
            let [Some(left), Some(right)] = chunk else {
                return Err(error("chapter page is missing its image"));
            };
            Ok(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: location.to_string(),
                image_url: Some(format!(
                    "http://{SCRAMBLED_HOST}/?leftImage={}&rightImage={}",
                    query_component(left),
                    query_component(right)
                )),
                music_key: None,
            })
        })
        .collect()
}

pub(crate) fn pieces(url: &str) -> Result<Option<(String, String)>, SourceError> {
    let parsed = Url::parse(url).map_err(|err| error(err.to_string()))?;
    if parsed.host_str() != Some(SCRAMBLED_HOST) {
        return Ok(None);
    }
    let value = |key: &str| {
        parsed
            .query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
    };
    let left = value("leftImage").ok_or_else(|| error("Missing leftImage"))?;
    let right = value("rightImage").ok_or_else(|| error("Missing rightImage"))?;
    Ok(Some((left, right)))
}

pub(crate) async fn compose(
    source: &MangaThemesia,
    left: &str,
    right: &str,
) -> Result<Fetched, SourceError> {
    let left = decode_piece(source, left).await?;
    let right = decode_piece(source, right).await?;
    let mut canvas = RgbaImage::new(
        left.width() + right.width(),
        left.height().max(right.height()),
    );
    image::imageops::replace(&mut canvas, &left, 0, 0);
    image::imageops::replace(&mut canvas, &right, i64::from(left.width()), 0);
    let mut body = Vec::new();
    JpegEncoder::new_with_quality(&mut body, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgb8(
            DynamicImage::ImageRgba8(canvas).to_rgb8(),
        ))
        .map_err(|err| error(err.to_string()))?;
    Ok(Fetched {
        content_type: "image/jpeg".to_owned(),
        body,
    })
}

async fn decode_piece(source: &MangaThemesia, url: &str) -> Result<RgbaImage, SourceError> {
    let response = source.net.send(Request::get(url)).await?;
    let bytes: &[u8] = &response.body;
    let decoded = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| error(err.to_string()))?
        .decode()
        .map_err(|err| error(err.to_string()))?;
    Ok(decoded.to_rgba8())
}
