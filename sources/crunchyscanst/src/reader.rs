use super::{
    CrunchyScanSt, decode,
    parse::{self, Reader},
    parse_url,
};
use ext_common::{
    Request,
    api::{Fetched, Page, SChapter, SourceError},
    webview::{TurnstileOptions, turnstile_token},
};
use serde::Deserialize;

const REFUSED: &str = "Vérification refusée, réessayez";

#[derive(Deserialize)]
struct History {
    pages: i32,
}

#[derive(Deserialize)]
struct Verification {
    ok: bool,
}

impl CrunchyScanSt {
    async fn verify(&self, url: &str, key: &str) -> Result<(), SourceError> {
        let token =
            turnstile_token(self.webview.as_ref(), url, key, TurnstileOptions::default()).await?;
        let body = serde_json::json!({"token":token}).to_string().into_bytes();
        let request = Request::post(format!("{}/api/verify-turnstile", self.base), body)
            .header("Content-Type", "application/json")
            .header("Accept", "*/*")
            .header("Origin", &self.base)
            .header("Referer", url)
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "same-origin");
        let response = self.send(request).await?.success()?;
        let result: Verification = serde_json::from_slice(&response.body)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        if !result.ok {
            return Err(SourceError::Other(REFUSED.into()));
        }
        Ok(())
    }

    pub(super) async fn reader(&self, url: &str) -> Result<(String, Option<String>), SourceError> {
        let requested_at = (self.now)();
        let key = match parse::reader(&self.document(url, true).await?.success()?)? {
            Reader::Image(image, history) => return Ok((image, history)),
            Reader::Challenge(key) => key,
        };
        {
            let mut verified_at = self.verified_at.lock().await;
            if *verified_at < requested_at {
                self.verify(url, &key).await?;
                *verified_at = (self.now)();
            }
        }
        match parse::reader(&self.document(url, true).await?.success()?)? {
            Reader::Image(image, history) => Ok((image, history)),
            Reader::Challenge(_) => Err(SourceError::Other(REFUSED.into())),
        }
    }

    pub(super) async fn pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = format!("{}{}", self.base, chapter.url);
        let (image, history) = self.reader(&format!("{base}/1")).await?;
        let history: History = serde_json::from_str(history.as_deref().unwrap_or_default())
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let first = format!("{image}#{}", parse_url(&format!("{base}/1"))?.path());
        Ok((1..=history.pages)
            .map(|number| Page {
                index: number - 1,
                url: format!("{base}/{number}"),
                image_url: (number == 1).then(|| first.clone()),
                music_key: None,
            })
            .collect())
    }

    pub(super) async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let mut link = parse_url(url)?;
        let expiry = link
            .query_pairs()
            .find(|(key, _)| key == "e")
            .and_then(|(_, v)| v.parse::<i64>().ok());
        if let (Some(path), Some(expiry)) = (link.fragment(), expiry)
            && expiry <= (self.now)() / 1000 + 30
        {
            let (fresh, _) = self
                .reader(&format!("{}{}", self.base, decode(path)))
                .await?;
            link = parse_url(&fresh)?;
        }
        link.set_fragment(None);
        let request = Request::get(link.as_str())
            .header(
                "Accept",
                "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
            )
            .header("Priority", "i")
            .header("Referer", format!("{}/", self.base))
            .header("Sec-Fetch-Dest", "image")
            .header("Sec-Fetch-Mode", "no-cors")
            .header(
                "Sec-Fetch-Site",
                if link.origin() == parse_url(&self.base)?.origin() {
                    "same-origin"
                } else {
                    "cross-site"
                },
            );
        Ok(self.send(request).await?.success()?.into_fetched())
    }
}
