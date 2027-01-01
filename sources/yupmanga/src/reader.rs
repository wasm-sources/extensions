use super::{
    BASE, Page, ROOT, Request, Response, SourceError, Url, Yupmanga, encode, json, parse, series,
    xhr,
};
use ext_common::api::OpenOptions;
use ext_common::webview::with_session;
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use std::fmt::Write;
use std::time::Duration;
use url::form_urlencoded::Serializer;

const OUTDATED: &str = "Información desactualizada. Refresque la lista de capítulos.";
const LOAD_ERROR: &str = "No se pudo cargar el capítulo";
const CSP: &str = r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline' 'unsafe-eval'; img-src data:; font-src data:">"#;

#[derive(Deserialize)]
struct ChallengeResponse {
    #[serde(default)]
    success: bool,
    challenge_id: Option<String>,
    challenge_js: Option<String>,
}

#[derive(Deserialize)]
struct Access {
    #[serde(default)]
    success: bool,
    token: Option<String>,
    chapter_id: Option<String>,
    message: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Ticket {
    chapter: String,
    nonce: String,
}

fn form(path: &str, key: &str, id: &str, answer: Option<(&str, &str)>) -> Request {
    let mut body = Serializer::new(String::new());
    body.append_pair("chapter_key", key).append_pair("s", id);
    if let Some((challenge, value)) = answer {
        body.append_pair("challenge_id", challenge)
            .append_pair("answer", value);
    }
    Request::post(
        format!("{BASE}/ajax/{path}.php"),
        body.finish().into_bytes(),
    )
    .header("Content-Type", "application/x-www-form-urlencoded")
}

fn capture<'a>(pattern: &str, s: &'a str) -> Option<&'a str> {
    Some(Regex::new(pattern).ok()?.captures(s)?.get(1)?.as_str())
}

fn pages(html: &str, chapter: &str, token: &str) -> Result<Vec<Page>, SourceError> {
    let doc = Html::parse_document(html);
    let scripts = Selector::parse("script").map_err(|e| SourceError::Other(e.to_string()))?;
    let total = doc
        .select(&scripts)
        .map(|el| el.inner_html())
        .find(|s| s.contains("totalPages:"))
        .and_then(|s| capture(r"totalPages:\s*([0-9]+)", &s)?.parse::<i32>().ok())
        .ok_or_else(|| SourceError::Other(LOAD_ERROR.into()))?;
    Ok((1..=total).map(|page| {
let url=format!("{BASE}/image-proxy-v2.php?chapter={chapter}&page={page}&token={token}&context=reader");
Page{index:page-1,url:String::new(),image_url:Some(url),music_key:None}
}).collect())
}

fn ticket_request(ticket: &Ticket) -> Request {
    let boundary = "YupmangaFormBoundary";
    let mut body = String::new();
    for (name, value) in [
        ("identifier", "chapter_entrance"),
        ("chapter", &ticket.chapter),
        ("nonce", &ticket.nonce),
    ] {
        let _formatted = write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _formatted = write!(body, "--{boundary}--\r\n");
    Request::post(
        format!("{BASE}/ajax/complete_ad_interstitial.php"),
        body.into_bytes(),
    )
    .header(
        "Content-Type",
        format!("multipart/form-data; boundary={boundary}"),
    )
}

pub(super) fn isolated_html(html: &str) -> String {
    let offset = html
        .trim_start()
        .get(..9)
        .filter(|s| s.eq_ignore_ascii_case("<!doctype"))
        .and_then(|_| html.find('>'))
        .map_or(0, |i| i + 1);
    let mut page = html.to_owned();
    page.insert_str(offset, CSP);
    page
}

impl Yupmanga {
    pub(super) async fn solve(
        &self,
        url: &str,
        html: &str,
        js: &str,
    ) -> Result<String, SourceError> {
        let _guard = self.challenge.lock().await;
        let script = format!(
            "(async () => String(await new Function({})()))().catch(() => '')",
            serde_json::Value::from(js)
        );
        let options = OpenOptions::default().block_images(true);
        with_session(self.webview.as_ref(), options, |session| async move {
            session.load_html(url, &isolated_html(html)).await?;
            let result = session.eval_js(&script).await?;
            let answer: String = json(result.as_bytes())?;
            if answer.is_empty() {
                return Err(SourceError::Other("Error solving challenge".into()));
            }
            Ok(answer)
        })
        .await
    }

    async fn open(&self, key: &str, id: &str, url: &str) -> Result<(String, String), SourceError> {
        let html = self.document(url, ROOT).await?.text();
        let response = self
            .send(xhr(form("get_challenge", key, id, None), url))
            .await?
            .success()?;
        let challenge: ChallengeResponse = json(&response.body)?;
        let (true, Some(challenge_id), Some(js)) = (
            challenge.success,
            challenge.challenge_id,
            challenge.challenge_js,
        ) else {
            return Err(SourceError::Other("Error fetching challenge".into()));
        };
        let answer = self.solve(url, &html, &js).await?;
        let request = form("open_chapter", key, id, Some((&challenge_id, &answer)));
        let response = self.send(xhr(request, url)).await?;
        let access: Access = json(&response.body)?;
        if response.code == 429 {
            return Err(SourceError::Other(
                access
                    .message
                    .unwrap_or_else(|| "Límite de lectura alcanzado".into()),
            ));
        }
        let token = access
            .token
            .filter(|_| access.success)
            .ok_or_else(|| SourceError::Other(access.error.unwrap_or_else(|| OUTDATED.into())))?;
        let chapter = access
            .chapter_id
            .ok_or_else(|| SourceError::Other(OUTDATED.into()))?;
        Ok((encode(&chapter), encode(&token)))
    }

    async fn interstitial(&self, response: &Response) -> Result<(), SourceError> {
        let html = response.text();
        let ticket: Ticket = json(
            capture(r"adTicket\s*=\s*(\{[^}]*\})", &html)
                .ok_or_else(|| SourceError::Other(LOAD_ERROR.into()))?
                .as_bytes(),
        )?;
        let delay = capture(r"let\s+countdown\s*=\s*([0-9]+)", &html)
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(8);
        std::thread::sleep(Duration::from_secs(delay.into()));
        for _ in 0..3 {
            if self
                .send(xhr(ticket_request(&ticket), &response.url))
                .await?
                .code
                != 409
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
        Ok(())
    }

    pub(super) async fn reader(&self, url: &str) -> Result<Vec<Page>, SourceError> {
        let (key, id) = url
            .split_once('#')
            .filter(|(key, id)| parse::valid_key(key) && !id.is_empty())
            .ok_or_else(|| SourceError::Other(OUTDATED.into()))?;
        let series_url = series(id);
        let (chapter, token) = self.open(key, id, &series_url).await?;
        let reader = format!("{BASE}/reader_v2.php?chapter={chapter}&token={token}&page=1");
        let mut response = self.document(&reader, &series_url).await?;
        if Url::parse(&response.url).is_ok_and(|u| u.path() == "/box-modal.php") {
            self.interstitial(&response).await?;
            response = self.document(&reader, &response.url).await?;
        }
        pages(&response.text(), &chapter, &token)
    }
}
