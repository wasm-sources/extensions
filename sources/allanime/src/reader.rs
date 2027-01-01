use crate::{AllManga, BASE, PROXY, chapter_parts, error};
use ext_common::Request;
use ext_common::api::{OpenOptions, Page, SChapter, SourceError, WebViewSession};
use ext_common::webview::{TurnstileOptions, turnstile_token, with_session};
use serde::Serialize;
use serde_json::{Value, json};
use url::Url;

const QUERY: &str = include_str!("pages.graphql");
const KEY: &str = "0x4AAAAAADXpHZ1lTeqKwhch";
const HTML: &str = r#"<link rel="icon" href="data:,">"#;
const SCRIPT: &str = include_str!("crypto.bundle");

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Extensions<'a> {
    k: &'static str,
    aa_req: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    captcha: Option<Captcha<'a>>,
}
#[derive(Serialize)]
struct Captcha<'a> {
    token: &'a str,
    provider: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Variables<'a> {
    manga_id: &'a str,
    translation_type: &'static str,
    chapter_string: &'a str,
    limit: u8,
    offset: u8,
}

async fn crypto(session: &dyn WebViewSession, input: &Value) -> Result<Value, SourceError> {
    let raw = session
        .eval_js(&format!("globalThis.readerCrypto({input})"))
        .await?;
    serde_json::from_str(&raw).map_err(error)
}
impl AllManga {
    async fn fetch_pages(
        &self,
        variables: &Variables<'_>,
        token: Option<&str>,
    ) -> Result<Vec<Page>, SourceError> {
        with_session(
            self.webview.as_ref(),
            OpenOptions::default(),
            |session| async move {
                session.load_html("https://mkissa.to/", HTML).await?;
                session.eval_js(SCRIPT).await?;
                let timestamp = (self.now)() / 300_000 * 300_000;
                let signature =
                    crypto(session.as_ref(), &json!({"query":QUERY,"ts":timestamp})).await?;
                let extensions = Extensions {
                    k: "k9",
                    aa_req: signature
                        .as_str()
                        .ok_or_else(|| error("Invalid signature"))?
                        .into(),
                    captcha: token.map(|token| Captcha {
                        token,
                        provider: "turnstile1",
                    }),
                };
                let data = self.graphql(QUERY, variables, Some(extensions)).await?;
                let payload = data
                    .pointer("/tobeparsed")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str()
                    .ok_or_else(|| error("Missing encrypted pages"))?;
                let pages = crypto(session.as_ref(), &json!({"payload":payload})).await?;
                parse_pages(&pages)
            },
        )
        .await
    }

    pub(super) async fn pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (manga_id, slug) = chapter_parts(chapter)?;
        let chapter_string = slug
            .strip_prefix("chapter-")
            .and_then(|s| s.strip_suffix("-sub"))
            .unwrap_or(&slug);
        let variables = Variables {
            manga_id,
            translation_type: "sub",
            chapter_string,
            limit: 10,
            offset: 0,
        };
        match self.fetch_pages(&variables, None).await {
            Err(SourceError::Other(message)) if message == "NEED_CAPTCHA" => {
                let token = turnstile_token(
                    self.webview.as_ref(),
                    "https://mkissa.to/",
                    KEY,
                    TurnstileOptions::default(),
                )
                .await?;
                self.fetch_pages(&variables, Some(&token)).await
            }
            result => result,
        }
    }
}

fn parse_pages(data: &Value) -> Result<Vec<Page>, SourceError> {
    let Some((server, images)) = data
        .pointer("/chapterPages/edges")
        .unwrap_or(&serde_json::Value::Null)
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|server| {
            server["pictureUrls"]
                .as_array()
                .map(|images| (server, images))
        })
    else {
        return Ok(vec![]);
    };
    if images.is_empty() {
        return Ok(vec![]);
    }
    let base = Url::parse(
        server["pictureUrlHead"]
            .as_str()
            .ok_or_else(|| error("Missing image host"))?,
    )
    .map_err(error)?;
    images
        .iter()
        .enumerate()
        .map(|(index, image)| {
            let url = base
                .join(
                    image["url"]
                        .as_str()
                        .ok_or_else(|| error("Missing image URL"))?,
                )
                .map_err(error)?;
            if !matches!(url.scheme(), "https" | "http") {
                return Err(error("Invalid image URL"));
            }
            Ok(Page {
                index: i32::try_from(index).map_err(error)?,
                url: String::new(),
                image_url: Some(url.into()),
                music_key: None,
            })
        })
        .collect()
}

pub(crate) fn image_url(url: &str, quality: Option<&str>) -> Result<String, SourceError> {
    let Some(width) = quality.filter(|w| *w != "original") else {
        return Ok(url.into());
    };
    let url = Url::parse(url).map_err(error)?;
    let host = url.host_str().ok_or_else(|| error("Missing image host"))?;
    Ok(format!("{PROXY}/{host}{}?w={width}", url.path()))
}

pub(crate) fn image_request(url: &str) -> Result<Request, SourceError> {
    let url = Url::parse(url).map_err(error)?;
    let request = Request::get(url.as_str())
        .header(
            "Accept",
            "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
        )
        .header("Priority", "i");
    if url.scheme() != "https" {
        return Ok(request);
    }
    let site = match url.host_str() {
        Some("mkissa.to") if url.port().is_none() => "same-origin",
        Some(host) if host == "mkissa.to" || host.ends_with(".mkissa.to") => "same-site",
        _ => "cross-site",
    };
    let request = request
        .header("Referer", format!("{BASE}/"))
        .header("Sec-Fetch-Site", site)
        .header("Sec-Fetch-Dest", "image")
        .header("Sec-Fetch-Mode", "no-cors");
    Ok(if site == "cross-site" {
        request.header("Sec-Fetch-Storage-Access", "active")
    } else {
        request
    })
}
