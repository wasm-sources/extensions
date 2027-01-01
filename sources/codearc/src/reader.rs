use std::collections::{HashMap, VecDeque};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ext_common::api::Fetched;
use ext_common::webview::{TurnstileOptions, turnstile_token};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{BASE, CodeArc, Fetch, Request, Response, SourceError, Url, decoded, error, xhr};

#[derive(Deserialize)]
struct Access {
    ok: bool,
    #[serde(default)]
    challenge: bool,
    sitekey: Option<String>,
}

#[derive(Deserialize)]
struct Batch {
    items: Vec<Image>,
    total: usize,
}
#[derive(Deserialize)]
pub struct Image {
    orden: i32,
    pub imagen_url: String,
}

pub(crate) type Cache = VecDeque<(String, HashMap<i32, String>)>;

fn expiry(token: &str) -> Option<i64> {
    let (payload, _) = token.split_once('.')?;
    let data = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice::<Value>(&data)
        .ok()?
        .get("exp")?
        .as_i64()?
        .checked_mul(1000)
}

fn cookie_expiry(response: &Response) -> i64 {
    response
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
        .find_map(|(_, v)| {
            v.strip_prefix("codearc_reader=")
                .and_then(|raw| expiry(raw.split(';').next()?))
        })
        .unwrap_or(i64::MAX)
}

fn endpoint(chapter: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(chapter).map_err(error)?;
    let mut parts = url.path_segments().ok_or(SourceError::NotFound)?.skip(1);
    let slug = decoded(parts.next().ok_or(SourceError::NotFound)?).into_owned();
    let number = decoded(parts.next().ok_or(SourceError::NotFound)?).into_owned();
    url.set_path("/api/mangas/reader-pages");
    url.set_query(None);
    url.set_fragment(None);
    url.query_pairs_mut()
        .append_pair("slug", &slug)
        .append_pair("capitulo", &number)
        .append_pair("offset", "0")
        .append_pair("limit", "100");
    Ok(url.as_str().replace('+', "%20"))
}

fn parameter(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|p| p.0 == key)
        .map(|p| p.1.into_owned())
}

fn expired(url: &Url, now: i64) -> bool {
    parameter(url, "access")
        .and_then(|token| expiry(&token))
        .is_some_and(|exp| exp <= now)
}

fn cached(cache: &mut Cache, key: &str, page: i32, url: &Url, now: i64) -> Option<Url> {
    let i = cache.iter().position(|item| item.0 == key)?;
    let entry = cache.remove(i)?;
    cache.push_front(entry);
    let cached = Url::parse(cache.front()?.1.get(&page)?).ok()?;
    (!expired(&cached, now) && parameter(&cached, "access") != parameter(url, "access"))
        .then_some(cached)
}

impl CodeArc {
    async fn post_access(&self, body: Value) -> Result<Response, SourceError> {
        let request = Request::post(
            format!("{BASE}/api/mangas/reader-access"),
            body.to_string().into_bytes(),
        )
        .header("Content-Type", "application/json; charset=utf-8")
        .header("X-Codearc-Reader", "1")
        .header("Origin", BASE);
        self.net.send(xhr(request)).await
    }

    async fn grant(&self, chapter: &str) -> Result<i64, SourceError> {
        let response = self.post_access(json!({})).await?;
        let access: Access = serde_json::from_slice(&response.body).map_err(error)?;
        if access.ok {
            return Ok(cookie_expiry(&response));
        }
        let key = access
            .sitekey
            .filter(|_| access.challenge)
            .ok_or_else(|| error("Reader access was not granted"))?;
        let token = turnstile_token(
            self.webview.as_ref(),
            chapter,
            &key,
            TurnstileOptions {
                action: Some("reader".into()),
                ..TurnstileOptions::default()
            },
        )
        .await?;
        let response = self.post_access(json!({"token":token})).await?.success()?;
        if !serde_json::from_slice::<Access>(&response.body)
            .map_err(error)?
            .ok
        {
            return Err(error("Reader verification failed"));
        }
        Ok(cookie_expiry(&response))
    }

    async fn batch(&self, endpoint: &str, offset: usize) -> Result<Response, SourceError> {
        self.net
            .send(xhr(Request::get(format!("{endpoint}&offset={offset}"))))
            .await
    }

    pub async fn reader_pages(
        &self,
        chapter: &str,
        offset: Option<usize>,
    ) -> Result<Vec<Image>, SourceError> {
        let endpoint = endpoint(chapter)?;
        let mut access = self.access.lock().await;
        let needs_access = access.is_none_or(|expiry| expiry <= (self.now)());
        if needs_access {
            *access = Some(self.grant(chapter).await?);
        }
        drop(access);
        let start = offset.unwrap_or_default();
        let mut response = self.batch(&endpoint, start).await?;
        if response.code == 403 && !needs_access {
            let body: Value = serde_json::from_slice(&response.body).map_err(error)?;
            let reason = body
                .pointer("/error")
                .unwrap_or(&serde_json::Value::Null)
                .as_str()
                .unwrap_or_default();
            if reason != "READER_ACCESS_REQUIRED" {
                return Err(error(format!("Reader pages HTTP 403: {reason}")));
            }
            let mut access = self.access.lock().await;
            *access = None;
            *access = Some(self.grant(chapter).await?);
            drop(access);
            response = self.batch(&endpoint, start).await?;
        }
        if !response.is_success() {
            return Err(error(format!("Reader pages HTTP {}", response.code)));
        }
        let Batch { mut items, total } = serde_json::from_slice(&response.body).map_err(error)?;
        if offset.is_none() && items.len() >= 100 && items.len() < total {
            for next in (100..total).step_by(100) {
                let batch = self.batch(&endpoint, next).await?.success()?;
                items.extend(
                    serde_json::from_slice::<Batch>(&batch.body)
                        .map_err(error)?
                        .items,
                );
            }
        }
        Ok(items)
    }

    async fn refresh(
        &self,
        key: &str,
        chapter: &str,
        page: i32,
        url: &Url,
    ) -> Result<String, SourceError> {
        let mut cache = self.cache.lock().await;
        if let Some(cached) = cached(&mut cache, key, page, url, (self.now)()) {
            return Ok(cached.into());
        }
        let offset = usize::try_from(page.saturating_sub(1)).unwrap_or_default() / 100 * 100;
        let images = self.reader_pages(chapter, Some(offset)).await?;
        let mut pages = HashMap::new();
        for image in images {
            pages.insert(image.orden, image.imagen_url);
        }
        let result = pages
            .get(&page)
            .ok_or_else(|| {
                error(format!(
                    "Reader page {key}/{page} missing from offset {offset}"
                ))
            })?
            .clone();
        if let Some((_, old)) = cache.front_mut().filter(|p| p.0 == key) {
            old.extend(pages);
        } else {
            cache.push_front((key.into(), pages));
            cache.truncate(4);
            drop(cache);
        }
        Ok(result)
    }

    pub async fn image(&self, link: &str) -> Result<Fetched, SourceError> {
        let url = Url::parse(link).map_err(error)?;
        let (Some(slug), Some(number), Some(page)) = (
            parameter(&url, "reader_slug"),
            parameter(&url, "reader_chapter"),
            parameter(&url, "reader_page").and_then(|p| p.parse::<i32>().ok()),
        ) else {
            return Ok(self.get(link, Fetch::Image).await?.into_fetched());
        };
        let key = format!("{BASE}/{slug}/{number}");
        let url = cached(
            &mut *self.cache.lock().await,
            &key,
            page,
            &url,
            (self.now)(),
        )
        .unwrap_or(url);
        if !expired(&url, (self.now)()) {
            let response = self.net.send(Fetch::Image.request(url.as_str())?).await?;
            if response.code != 403 {
                return Ok(response.success()?.into_fetched());
            }
        }
        let mut chapter = Url::parse(BASE).map_err(error)?;
        chapter
            .path_segments_mut()
            .map_err(|()| SourceError::NotFound)?
            .extend(["reader", &slug, &number, "cascade"]);
        let fresh = self.refresh(&key, chapter.as_str(), page, &url).await?;
        Ok(self.get(&fresh, Fetch::Image).await?.into_fetched())
    }
}
