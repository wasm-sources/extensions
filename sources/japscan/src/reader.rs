use super::{BASE, Fetch, Japscan, scripts};
use ext_common::{
    api::{OpenOptions, Page, SourceError, WaitUntil},
    webview::with_session,
};

const SOLVE: &str = "Résolvez le captcha de ce chapitre depuis la WebView et réouvrez le chapitre.";
const POLL: &str = "window.__japscanQueue.length ? {image:window.__japscanQueue.shift()} : null";
const READY: &str = "!(window.__captcha && window.__captcha.needed)";
fn error() -> SourceError {
    SourceError::Other("Erreur lors de la récupération des pages".into())
}

fn captcha(html: &str) -> bool {
    regex::Regex::new(r"window\.__captcha\s*=\s*\{\s*needed\s*:\s*true")
        .is_ok_and(|r| r.is_match(html))
}

fn hooks(strip: bool) -> String {
    let hook = if strip {
        scripts::STRIP_HOOK
    } else {
        scripts::PAGINATED_HOOK
    };
    format!("window.__japscanQueue=[];{}\n{hook}", scripts::AD)
}

fn restricted(html: &str) -> String {
    let mut policy = String::from("default-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:");
    for host in [
        "japscan.foo",
        "cdnjs.cloudflare.com",
        "code.jquery.com",
        "cdn.jsdelivr.net",
        "fonts.googleapis.com",
        "fonts.gstatic.com",
        "challenges.cloudflare.com",
    ] {
        use std::fmt::Write;
        let _formatted = write!(policy, " {host} *.{host}");
    }
    let meta = format!(r#"<meta http-equiv="Content-Security-Policy" content="{policy}">"#);
    if let Some(at) = html.to_ascii_lowercase().find("<head>") {
        let (head, body) = html.split_at(at + 6);
        format!("{head}{meta}{body}")
    } else {
        format!("{meta}{html}")
    }
}

#[derive(serde::Deserialize)]
struct Captured {
    image: String,
}

impl Japscan {
    async fn challenged(&self, url: &str) -> Result<bool, SourceError> {
        let req = Fetch::Document
            .request(url, BASE)?
            .header("Cache-Control", "no-cache");
        Ok(captcha(&self.send(req).await?.success()?.text()))
    }

    async fn solve(&self, url: &str) -> Result<(), SourceError> {
        if !self.challenged(url).await? {
            return Ok(());
        }
        if let Ok(home) = self.get(BASE, Fetch::Document).await {
            let _preload = with_session(
                self.webview.as_ref(),
                OpenOptions::default().timeout_ms(8000),
                |session| async move {
                    session.load_html(BASE, &home.text()).await?;
                    session
                        .wait_for_js(
                            "document.readyState === 'complete' && performance.now() >= 200",
                            8000,
                        )
                        .await
                },
            )
            .await;
        }
        if !self.challenged(url).await? {
            return Ok(());
        }
        with_session(
            self.webview.as_ref(),
            OpenOptions::default().timeout_ms(120_000),
            |session| async move {
                session.goto(url, &[], WaitUntil::Load).await?;
                session.wait_for_js(READY, 120_000).await
            },
        )
        .await
        .map_err(|_error| SourceError::Other(SOLVE.into()))?;
        if self.challenged(url).await? {
            return Err(SourceError::Other(SOLVE.into()));
        }
        Ok(())
    }

    async fn capture_pages(
        &self,
        url: &str,
        html: &str,
        strip: bool,
    ) -> Result<Option<Vec<Page>>, SourceError> {
        let options = OpenOptions::default()
            .timeout_ms(1_800_000)
            .viewport(1920, 16384);
        with_session(self.webview.as_ref(), options, |session| async move {
            session.add_init_script(&hooks(strip)).await?;
            session.load_html(url, &restricted(html)).await?;
            session
                .eval_js(if strip {
                    scripts::STRIP_DRIVER
                } else {
                    scripts::PAGINATED_DRIVER
                })
                .await?;
            let mut pages = vec![];
            let start = std::time::Instant::now();
            loop {
                let elapsed = start.elapsed().as_millis();
                if elapsed >= 1_800_000 {
                    return Err(error());
                }
                let timeout = if elapsed < 180_000 { 180_000 } else { 60_000 };
                let raw = session.wait_for_js(POLL, timeout).await?;
                let data: Captured = serde_json::from_str(&raw).map_err(|_error| error())?;
                match data.image.as_str() {
                    "mismatch" => return Ok(None),
                    "done" => return Ok(Some(pages)),
                    s if s.starts_with("data:image/") && s.contains(";base64,") => {
                        pages.push(Page {
                            index: i32::try_from(pages.len()).map_err(|_error| error())?,
                            url: String::new(),
                            image_url: Some(data.image),
                            music_key: None,
                        });
                    }
                    _ => (),
                }
            }
        })
        .await
    }

    pub(super) async fn pages(&self, path: &str) -> Result<Vec<Page>, SourceError> {
        let _guard = self.capture.lock().await;
        let url = format!("{BASE}{path}");
        self.solve(&url).await?;
        let html = self.get(&url, Fetch::Document).await?.text();
        let strip = matches!(
            path.trim_start_matches('/').split('/').next(),
            Some("manhwa" | "manhua")
        );
        for mode in [strip, !strip] {
            if let Some(pages) = self.capture_pages(&url, &html, mode).await? {
                return if pages.is_empty() {
                    Err(error())
                } else {
                    Ok(pages)
                };
            }
        }
        Err(error())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests.rs"]
mod tests;
