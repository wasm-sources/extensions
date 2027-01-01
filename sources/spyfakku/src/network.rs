use crate::SpyFakku;
use ext_common::{
    Net, Request, Response,
    api::{OpenOptions, SourceError, WaitUntil},
    webview::with_session,
};
use scraper::{Html, Selector};
use std::time::{Duration, Instant};
use url::Url;

const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const TIMEOUT: u32 = 20_000;

fn challenged(body: &[u8]) -> bool {
    let peek = body.get(..5 * 1024 * 1024).unwrap_or(body);
    let marker = b"anubis_challenge";
    peek.windows(marker.len()).any(|part| part == marker)
        && Selector::parse("script#anubis_challenge").is_ok_and(|s| {
            Html::parse_document(&String::from_utf8_lossy(peek))
                .select(&s)
                .next()
                .is_some()
        })
}

impl SpyFakku {
    pub(super) async fn get(&self, url: &str, image: bool) -> Result<Response, SourceError> {
        let mut req = Request::get(url)
            .header("User-Agent", UA)
            .header("Referer", format!("{}/", self.base()))
            .header("Sec-Fetch-Site", "same-origin");
        req = if image {
            req.header(
                "Accept",
                "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
            )
            .header("Sec-Fetch-Dest", "image")
            .header("Sec-Fetch-Mode", "no-cors")
            .header("Priority", "i")
        } else {
            req.header("Accept", "*/*")
                .header("Sec-Fetch-Dest", "empty")
                .header("Sec-Fetch-Mode", "cors")
                .header("Priority", "u=1, i")
        };
        self.send(req).await
    }

    async fn dispatch(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.limit.wait(2, 1);
        }
        self.net.send(request).await
    }

    pub(super) async fn send(&self, req: Request) -> Result<Response, SourceError> {
        if !Url::parse(&req.url)
            .ok()
            .and_then(|url| url.host_str().map(|host| host.contains("airdns")))
            .unwrap_or(false)
        {
            return self.dispatch(req).await;
        }
        let response = self.dispatch(req.clone()).await?;
        if !challenged(&response.body) {
            return Ok(response);
        }
        drop(response);
        let auth = self.solve(&req).await?;
        self.dispatch(req.header("Cookie", auth)).await
    }

    async fn solve(&self, req: &Request) -> Result<String, SourceError> {
        let _guard = self.challenge.lock().await;
        let mut options = OpenOptions::default().timeout_ms(TIMEOUT);
        if let Some((_, ua)) = req
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("user-agent"))
        {
            options = options.user_agent(ua);
        }
        let deadline = Instant::now() + Duration::from_millis(TIMEOUT.into());
        with_session(self.view.as_ref(), options, |session| async move {
            session.goto(&req.url, &[], WaitUntil::Load).await?;
            loop {
                if let Some(cookie) = session
                    .cookies(Some(&req.url))
                    .await?
                    .into_iter()
                    .find(|c| c.name.contains("anubis-auth") && !c.value.trim().is_empty())
                {
                    return Ok(format!("{}={}", cookie.name, cookie.value));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(SourceError::Other(
                        "Failed to resolve challenge in WebView".into(),
                    ));
                }
                std::thread::sleep(remaining.min(Duration::from_millis(500)));
            }
        })
        .await
    }
}
