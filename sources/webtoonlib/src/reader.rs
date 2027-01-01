use crate::{API, BASE, WebtoonLib, decode, error, segment};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ext_common::{
    Request,
    api::{Fetched, Page, SourceError},
    webview::with_session,
};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Access {
    enabled: bool,
    verified: bool,
    site_key: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reader {
    chapter_type: String,
    pages: Vec<String>,
    manifest_url: Option<String>,
    #[serde(default, rename = "readerAccessRequired")]
    access_required: bool,
}
impl Reader {
    fn needs_access(&self) -> bool {
        self.access_required && self.pages.is_empty() && self.manifest_url.is_none()
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    source_language: String,
    pages: Vec<ManifestPage>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestPage {
    clean_image_url: String,
    original_image_url: String,
    bubbles: Vec<Value>,
}

impl ManifestPage {
    fn image(self, english: bool) -> Result<String, SourceError> {
        if english || self.bubbles.is_empty() {
            return Ok(self.original_image_url);
        }
        let mut url = Url::parse(&self.clean_image_url).map_err(error)?;
        url.set_fragment(Some(&segment(
            &serde_json::to_string(&self.bubbles).map_err(error)?,
        )));
        Ok(url.into())
    }
}

pub(crate) const HTML: &str = r#"<!doctype html><link rel="icon" href="data:,"><canvas></canvas>"#;
pub(crate) fn script(image: &Fetched, bubbles: &[Value]) -> String {
    let mime = if image.content_type.starts_with("image/") {
        &image.content_type
    } else {
        "image/jpeg"
    };
    let data = Value::String(format!(
        "data:{mime};base64,{}",
        STANDARD.encode(&image.body)
    ));
    format!(
        "({})({data},{})",
        include_str!("canvas.ts"),
        Value::Array(bubbles.to_vec())
    )
}
impl WebtoonLib {
    async fn open_reader(&self) -> Result<(), SourceError> {
        let _guard = self.reader_access.lock().await;
        let access: Access = self.json(&format!("{API}/reader-content/access")).await?;
        if access.enabled && !access.verified {
            self.verify(
                &access
                    .site_key
                    .ok_or_else(|| error("Missing reader site key"))?,
                "reader-content",
                "reader-content/access",
            )
            .await?;
        }
        Ok(())
    }

    pub async fn pages(&self, chapter: &str) -> Result<Vec<Page>, SourceError> {
        let path = chapter
            .split('/')
            .map(segment)
            .collect::<Vec<_>>()
            .join("/");
        let url = format!("{API}/chapters/by-slug/{path}?languageCode=en");
        let mut reader: Reader = self.json(&url).await?;
        if reader.needs_access() {
            self.open_reader().await?;
            reader = self.json(&url).await?;
            if reader.needs_access() {
                return Err(error("Open a chapter in WebView to pass the site's check"));
            }
        }
        let images = if reader.chapter_type == "SOFTSUB" {
            let manifest: Manifest = self
                .json(
                    &reader
                        .manifest_url
                        .ok_or_else(|| error("Missing reader manifest"))?,
                )
                .await?;
            manifest
                .pages
                .into_iter()
                .map(|p| p.image(manifest.source_language == "en"))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            reader.pages
        };
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(i, image)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    pub async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let (url, fragment) = url
            .split_once('#')
            .map_or((url, None), |(u, f)| (u, Some(f)));
        let image = self
            .send(
                Request::get(url)
                    .header(
                        "Accept",
                        "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
                    )
                    .header("Sec-Fetch-Dest", "image")
                    .header("Sec-Fetch-Mode", "no-cors"),
            )
            .await?
            .into_fetched();
        let Some(fragment) = fragment else {
            return Ok(image);
        };
        let bubbles: Vec<Value> = serde_json::from_str(&decode(fragment)).map_err(error)?;
        let script = script(&image, &bubbles);
        with_session(
            self.view.as_ref(),
            ext_common::api::OpenOptions::default(),
            |session| async move {
                session.load_html(BASE, HTML).await?;
                let raw = session.eval_js(&script).await?;
                let data: String = serde_json::from_str(&raw).map_err(error)?;
                let jpeg = data
                    .strip_prefix("data:image/jpeg;base64,")
                    .ok_or_else(|| error("Expected canvas JPEG"))?;
                Ok(Fetched {
                    content_type: "image/jpeg".into(),
                    body: STANDARD.decode(jpeg).map_err(error)?,
                })
            },
        )
        .await
    }
}
