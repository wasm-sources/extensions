use std::collections::HashMap;

use ext_common::api::{Fetched, SourceError};
use ext_common::webview::{TurnstileOptions, turnstile_token};
use ext_common::{Request, Response};
use scraper::Html;
use serde::Deserialize;
use url::Url;

use crate::{HentaiCube, error, parse::first};

struct Reader {
    api: String,
    key: String,
    body: Vec<u8>,
}

impl Reader {
    fn parse(response: &Response) -> Result<Self, SourceError> {
        let html = Html::parse_document(&response.text());
        let el = first(html.root_element(), ".msr-reader")
            .ok_or_else(|| error("Không tìm thấy trình đọc truyện"))?;
        let attr = |name: &str| {
            el.attr(name)
                .ok_or_else(|| error(format!("Missing {name}")))
        };
        let path = attr("data-msr-api")?;
        let api = Url::parse(&response.url)
            .and_then(|base| base.join(path))
            .map_err(|e| error(e.to_string()))?;
        if path.is_empty() || !matches!(api.scheme(), "http" | "https") {
            return Err(error("Invalid reader API"));
        }
        let manga = attr("data-msr-manga")?
            .parse::<i32>()
            .map_err(|e| error(e.to_string()))?;
        let chapter = attr("data-msr-chapter")?
            .parse::<i32>()
            .map_err(|e| error(e.to_string()))?;
        Ok(Self {
            api: api.into(),
            key: el.attr("data-msr-key").unwrap_or_default().into(),
            body: format!(r#"{{"manga":{manga},"chapter":{chapter}}}"#).into_bytes(),
        })
    }

    fn request(&self, chapter: &str, method: &str, body: Vec<u8>) -> Result<Request, SourceError> {
        Ok(Request::post(format!("{}{method}", self.api), body)
            .header("Referer", chapter)
            .header(
                "Origin",
                Url::parse(chapter)
                    .map_err(|e| error(e.to_string()))?
                    .origin()
                    .ascii_serialization(),
            )
            .header("Accept", "application/json")
            .header("Content-Type", "application/json; charset=utf-8")
            .header("X-MSR-Request", "1")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Dest", "empty"))
    }
}

#[derive(Deserialize)]
struct Pages {
    items: Vec<String>,
}

pub(super) struct Renewed {
    chapter: String,
    fetched_at: i64,
    urls: HashMap<String, String>,
}

impl Renewed {
    fn valid(&self, chapter: &str, now: i64) -> bool {
        self.chapter == chapter && (0..120_000).contains(&now.saturating_sub(self.fetched_at))
    }
}

impl HentaiCube {
    pub(super) async fn images(&self, chapter: &str) -> Result<Vec<String>, SourceError> {
        let reader = Reader::parse(&self.document(chapter).await?.success()?)?;
        let request = reader.request(chapter, "pages", reader.body.clone())?;
        let mut response = self.send(request.clone()).await?;
        if response.code == 401 {
            let options = TurnstileOptions {
                action: Some("msr_read".into()),
                ..Default::default()
            };
            let token = turnstile_token(self.view.as_ref(), chapter, &reader.key, options).await?;
            let body = serde_json::to_vec(&serde_json::json!({"token":token}))
                .map_err(|e| error(e.to_string()))?;
            self.send(reader.request(chapter, "verify", body)?)
                .await?
                .success()?;
            response = self.send(request).await?;
        }
        let body = response.success()?.body;
        let pages: Pages =
            serde_json::from_slice(body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body))
                .map_err(|e| error(e.to_string()))?;
        Ok(pages.items)
    }

    pub(super) async fn image(&self, url: &str, chapter: &str) -> Result<Response, SourceError> {
        self.send(
            Request::get(url)
                .header("Referer", chapter)
                .header(
                    "Accept",
                    "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
                )
                .header("Sec-Fetch-Dest", "image")
                .header("Sec-Fetch-Mode", "no-cors"),
        )
        .await
    }

    async fn renew(&self, chapter: &str, path: &str) -> Result<String, SourceError> {
        let mut cache = self.renewed.lock().await;
        let now = (self.now)();
        if !cache
            .as_ref()
            .is_some_and(|entry| entry.valid(chapter, now))
        {
            let mut urls = HashMap::new();
            for image in self.images(chapter).await? {
                let url = Url::parse(&image).map_err(|e| error(e.to_string()))?;
                urls.insert(url.path().to_owned(), image);
            }
            *cache = Some(Renewed {
                chapter: chapter.into(),
                fetched_at: now,
                urls,
            });
        }
        cache
            .as_ref()
            .and_then(|entry| entry.urls.get(path))
            .cloned()
            .ok_or_else(|| error("Hãy xóa bộ nhớ đệm chương rồi mở lại chương"))
    }

    pub(super) async fn download(
        &self,
        image: &str,
        chapter: &str,
    ) -> Result<Fetched, SourceError> {
        let url = Url::parse(image).map_err(|e| error(e.to_string()))?;
        if !url.query_pairs().any(|(k, _)| k == "expires") {
            return self
                .image(image, chapter)
                .await?
                .success()
                .map(Response::into_fetched);
        }
        let cached = self
            .renewed
            .lock()
            .await
            .as_ref()
            .filter(|r| r.valid(chapter, (self.now)()))
            .and_then(|r| r.urls.get(url.path()))
            .cloned();
        let mut response = self
            .image(cached.as_deref().unwrap_or(image), chapter)
            .await?;
        if response.code == 410 {
            let renewed = self.renew(chapter, url.path()).await?;
            response = self.image(&renewed, chapter).await?;
        }
        response.success().map(Response::into_fetched)
    }
}
