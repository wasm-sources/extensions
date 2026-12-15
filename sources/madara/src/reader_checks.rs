use std::time::Duration;

use ext_common::api::SourceError;
use ext_common::{Request, Response};
use scraper::{ElementRef, Html, Selector};
use sha2::{Digest, Sha256};
use url::Url;

use crate::{Form, Madara, error};

const FORM_CLASS: &str = "mpo-welcome-actions";
const VERIFY_PATH: &str = "turnstile-verify";
const SERVICE_UNAVAILABLE: u16 = 503;
const PROOF_FIELD: &str = "mpo_welcome_w";
const STAMP_FIELD: &str = "mpo_welcome_t";

static ENDPOINT: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r#"endpoint\s*=\s*("[^"]+")"#).ok());

impl Madara {
    pub(crate) async fn answer_reader_checks(
        &self,
        request: &Request,
        response: Response,
    ) -> Result<Response, SourceError> {
        if response.code != SERVICE_UNAVAILABLE {
            return self.close_welcome_cards(request, response).await;
        }
        if turnstile_gate(&response.text()).is_some() {
            return Err(error("Open chapter in WebView and retry"));
        }
        Ok(response)
    }

    async fn close_welcome_cards(
        &self,
        request: &Request,
        mut response: Response,
    ) -> Result<Response, SourceError> {
        let mut cards = usize::MAX;
        loop {
            if !is_html(&response) {
                return Ok(response);
            }
            let html = response.text();
            if !html.contains(FORM_CLASS) {
                return Ok(response);
            }
            let Some((forms, body, dwell)) = welcome_form(&html) else {
                return Ok(response);
            };
            if forms >= cards {
                return Ok(response);
            }
            cards = forms;
            std::thread::sleep(Duration::from_secs(dwell));
            response = self
                .net
                .send(
                    Request::post(&request.url, body.0.into_bytes())
                        .header("Content-Type", "application/x-www-form-urlencoded")
                        .header("Referer", &request.url),
                )
                .await?;
        }
    }
}

fn turnstile_gate(html: &str) -> Option<()> {
    if !html.contains(VERIFY_PATH) {
        return None;
    }
    let document = Html::parse_document(html);
    let key = Selector::parse(".cf-turnstile[data-sitekey]").ok()?;
    document.select(&key).next()?.attr("data-sitekey")?;
    let endpoint = ENDPOINT.as_ref()?.captures(html)?.get(1)?.as_str();
    let endpoint: String = serde_json::from_str(endpoint).ok()?;
    Url::parse(&endpoint).ok().map(|_| ())
}

fn is_html(response: &Response) -> bool {
    response.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type")
            && value
                .split(';')
                .next()
                .and_then(|mime| mime.trim().split_once('/'))
                .is_some_and(|(_, subtype)| subtype.trim().eq_ignore_ascii_case("html"))
    })
}

fn welcome_form(html: &str) -> Option<(usize, Form, u64)> {
    let document = Html::parse_document(html);
    let forms_css = Selector::parse(&format!("form.{FORM_CLASS}")).ok()?;
    let forms: Vec<ElementRef<'_>> = document.select(&forms_css).collect();
    let form = *forms.first()?;
    let proof_css = Selector::parse(&format!("input[name={PROOF_FIELD}]")).ok()?;
    let stamp_css = Selector::parse(&format!("input[name={STAMP_FIELD}]")).ok()?;
    let inputs_css = Selector::parse("input[name]").ok()?;
    let proof = form.select(&proof_css).next()?;
    let stamp = form.select(&stamp_css).next()?.attr("value")?;
    let difficulty: u32 = proof.attr("data-bits")?.parse().ok()?;
    let dwell: u64 = form.value().attr("data-dwell")?.parse().ok()?;
    let mut body = Form::new();
    for input in form.select(&inputs_css) {
        let name = input.attr("name").unwrap_or_default();
        let value = if input == proof {
            solve(stamp, difficulty)
        } else {
            input.attr("value").unwrap_or_default().to_owned()
        };
        body.add(name, value);
    }
    Some((forms.len(), body, dwell))
}

fn solve(seed: &str, difficulty: u32) -> String {
    let mut nonce = 0_u64;
    loop {
        let digest = Sha256::digest(format!("{seed}|{nonce}"));
        if leading_zero_bits(digest.as_slice()) >= difficulty {
            return nonce.to_string();
        }
        nonce += 1;
    }
}

fn leading_zero_bits(digest: &[u8]) -> u32 {
    let mut bits = 0;
    for byte in digest {
        if *byte != 0 {
            return bits + byte.leading_zeros();
        }
        bits += 8;
    }
    bits
}
