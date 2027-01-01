use std::collections::VecDeque;
use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use ext_common::api::{Page, SourceError};
use ext_common::{Request, Response};
use regex::Regex;
use serde::Deserialize;
use url::Url;

use crate::html::Document;
use crate::{Madara, error, url};

const DRIVE: &str = "drive.google.com";
const PREVIEW: &str = "iframe[src*='drive.google.com/file/d/']";
static UPLOAD: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""https://drive\.google\.com/viewer/upload\?[^"]+""#).ok());
static PAYLOAD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"const\s+((?:\w+=)?(?:atob\('[^']+'\)[+,]\s*(?:\w+=)?)+)'([^']+)'").ok()
});
static KEY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"atob\('([^']+)'\)").ok());

#[derive(Deserialize)]
struct Session {
    meta: String,
    img: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    pages: i32,
    max_page_width: u32,
}

#[derive(Deserialize)]
struct ProtectedImages {
    images: Vec<String>,
}

pub(crate) fn find_files(doc: &Document) -> Vec<String> {
    doc.all(PREVIEW)
        .into_iter()
        .filter_map(|frame| {
            let src = doc.url(frame, "src")?;
            (src.host_str() == Some(DRIVE))
                .then(|| src.path_segments()?.nth(2).map(str::to_owned))?
        })
        .collect()
}

pub(crate) fn protected_pages(doc: &Document) -> Result<Vec<Page>, SourceError> {
    for script in doc.all("div.reading-content script") {
        let code: String = script.text().collect();
        if code.contains("split('').reverse().join('')") {
            return decode_images(&code).map(|images| {
                images
                    .into_iter()
                    .enumerate()
                    .map(|(index, image)| Page {
                        index: i32::try_from(index).unwrap_or(i32::MAX),
                        url: doc.location.to_string(),
                        image_url: Some(image),
                        music_key: None,
                    })
                    .collect()
            });
        }
    }
    Ok(Vec::new())
}

fn decode_images(code: &str) -> Result<Vec<String>, SourceError> {
    let Some((_, [parts, payload])) = PAYLOAD
        .as_ref()
        .and_then(|regex| regex.captures(code))
        .map(|capture| capture.extract())
    else {
        return Err(error("Protected payload not found"));
    };
    let key = KEY
        .as_ref()
        .into_iter()
        .flat_map(|regex| regex.captures_iter(parts))
        .map(|capture| {
            let (_, [part]) = capture.extract();
            decode(part)
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("");
    if key.is_empty() {
        return Err(error("Missing protected payload key"));
    }
    let cipher = decode(&payload.chars().rev().collect::<String>())?;
    let plaintext: Vec<_> = cipher
        .encode_utf16()
        .zip(key.encode_utf16().cycle())
        .map(|(byte, key)| byte ^ key)
        .collect();
    let plaintext = String::from_utf16(&plaintext).map_err(|err| error(err.to_string()))?;
    let images: ProtectedImages =
        serde_json::from_str(&plaintext).map_err(|err| error(err.to_string()))?;
    Ok(images.images)
}

fn decode(value: &str) -> Result<String, SourceError> {
    let decoder = if value.ends_with('=') {
        &STANDARD
    } else {
        &base64::engine::general_purpose::STANDARD_NO_PAD
    };
    let bytes = decoder
        .decode(value)
        .map_err(|err| error(err.to_string()))?;
    String::from_utf8(bytes).map_err(|err| error(err.to_string()))
}

fn preview_url(id: &str) -> Result<Url, SourceError> {
    let mut base = url("https://drive.google.com/")?;
    base.path_segments_mut()
        .map_err(|()| error("Invalid Drive preview URL"))?
        .extend(["file", "d", id, "preview"]);
    Ok(base)
}

fn unwrap_xssi<T: serde::de::DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    let body = response.text();
    let json = body
        .split_once('\n')
        .map_or_else(|| body.as_ref(), |(_, json)| json);
    serde_json::from_str(json).map_err(|err| error(err.to_string()))
}

impl Madara {
    async fn drive_session(
        &self,
        id: &str,
        chapter: &str,
    ) -> Result<(Url, Url, Session), SourceError> {
        let preview = preview_url(id)?;
        let response = self
            .send(Request::get(preview.as_str()).header("Referer", chapter))
            .await?
            .success()?;
        let body = response.text();
        let matched = UPLOAD
            .as_ref()
            .and_then(|regex| regex.find(&body))
            .ok_or_else(|| error("Google Drive cannot preview this file"))?;
        let upload: String =
            serde_json::from_str(matched.as_str()).map_err(|err| error(err.to_string()))?;
        let upload = url(&upload)?;
        let session = self.drive_json(&upload, &preview).await?;
        Ok((preview, upload, session))
    }

    async fn drive_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
        preview: &Url,
    ) -> Result<T, SourceError> {
        let response = self
            .send(
                Request::get(url.as_str())
                    .header("Referer", preview.as_str())
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        unwrap_xssi(&response)
    }

    pub(crate) async fn drive_pages(
        &self,
        files: Vec<String>,
        chapter: &str,
    ) -> Result<Vec<Page>, SourceError> {
        let mut pages = Vec::new();
        for file in files {
            let (preview, upload, session) = self.drive_session(&file, chapter).await?;
            let meta = upload
                .join(&session.meta)
                .map_err(|err| error(err.to_string()))?;
            let meta: Meta = self.drive_json(&meta, &preview).await?;
            let mut image = upload
                .join(&session.img)
                .map_err(|err| error(err.to_string()))?;
            let session = image
                .query_pairs()
                .find(|(name, _)| name == "id")
                .map(|(_, value)| value.into_owned())
                .ok_or_else(|| error("Missing Drive viewer session"))?;
            store_session(
                &mut *self.drive_sessions.lock().await,
                file.clone(),
                session,
            );
            image
                .query_pairs_mut()
                .append_pair("w", &meta.max_page_width.min(1600).to_string())
                .append_pair("webp", "true");
            image.set_fragment(Some(&file));
            for page in 0..meta.pages {
                let mut img = image.clone();
                img.query_pairs_mut().append_pair("page", &page.to_string());
                pages.push(Page {
                    index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                    url: preview.to_string(),
                    image_url: Some(img.into()),
                    music_key: None,
                });
            }
        }
        Ok(pages)
    }

    pub(crate) async fn fetch_drive_image(
        &self,
        request: Request,
        image: &Url,
    ) -> Option<Result<Response, SourceError>> {
        let file = image
            .fragment()
            .filter(|_| image.host_str() == Some(DRIVE))?;
        Some(self.drive_image(request, image, file).await)
    }

    async fn drive_image(
        &self,
        request: Request,
        image: &Url,
        file: &str,
    ) -> Result<Response, SourceError> {
        let session = self
            .drive_sessions
            .lock()
            .await
            .iter()
            .find(|(id, _)| id == file)
            .map(|(_, session)| session.clone());
        let first = session
            .as_deref()
            .map_or_else(|| request.clone(), |id| with_session(&request, image, id));
        let response = self.send(first).await?;
        if (200..300).contains(&response.code) || response.code == 429 {
            return Ok(response);
        }
        let refused = session.or_else(|| {
            image
                .query_pairs()
                .find(|(name, _)| name == "id")
                .map(|(_, value)| value.into_owned())
        });
        let mut cache = self.drive_sessions.lock().await;
        let renewed = if let Some((_, session)) = cache
            .iter()
            .find(|(id, session)| id == file && Some(session) != refused.as_ref())
        {
            session.clone()
        } else {
            let (_, upload, session) = self.drive_session(file, "").await?;
            let image = upload
                .join(&session.img)
                .map_err(|err| error(err.to_string()))?;
            let id = image
                .query_pairs()
                .find(|(name, _)| name == "id")
                .map(|(_, value)| value.into_owned())
                .ok_or_else(|| error("Missing Drive viewer session"))?;
            store_session(&mut cache, file.to_owned(), id.clone());
            id
        };
        drop(cache);
        self.send(with_session(&request, image, &renewed)).await
    }
}

fn store_session(cache: &mut VecDeque<(String, String)>, file: String, session: String) {
    cache.retain(|(id, _)| id != &file);
    cache.push_front((file, session));
    cache.truncate(20);
}

fn with_session(request: &Request, image: &Url, session: &str) -> Request {
    let mut url = image.clone();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(image.query_pairs().filter(|(key, _)| key != "id"))
        .append_pair("id", session);
    Request {
        url: url.into(),
        ..request.clone()
    }
}
