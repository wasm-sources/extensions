use crate::{BASE, ReiManga, error, xhr};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ext_common::{
    Request, Response,
    api::{Page, SourceError},
    webview::{TurnstileOptions, turnstile_token},
};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::Sha256;
use std::sync::Arc;
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Handoff {
    chapter: Chapter,
    reader_nonce: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    manga_id: i64,
    chapter_id: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    chapter_id: Option<i64>,
    nonce: &'a str,
    manga_id: i64,
}

impl Handoff {
    fn body(&self, token: bool) -> TokenRequest<'_> {
        TokenRequest {
            chapter_id: token.then_some(self.chapter.chapter_id),
            nonce: &self.reader_nonce,
            manga_id: self.chapter.manga_id,
        }
    }
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}
#[derive(Deserialize)]
struct Guard {
    kid: String,
    key: String,
    now: i64,
    expires_in: i64,
    turnstile_site_key: Option<String>,
}
#[derive(Deserialize)]
struct Pass {
    pass: String,
    expires_in: i64,
}
#[derive(Deserialize)]
struct Token {
    token: String,
}

#[derive(Clone)]
pub(super) struct ReaderSession {
    kid: String,
    key: Vec<u8>,
    offset: i64,
    expires: i64,
    site_key: Option<String>,
    pass: Option<(String, i64)>,
}

impl ReaderSession {
    fn pass(&self, now: i64) -> Option<&str> {
        self.pass
            .as_ref()
            .filter(|(_, expires)| now < expires.saturating_sub(60))
            .map(|(pass, _)| pass.as_str())
    }

    fn sign(&self, mut request: Request, now: i64) -> Result<Request, SourceError> {
        let ts = now.saturating_add(self.offset);
        let url = Url::parse(&request.url).map_err(|e| error(e.to_string()))?;
        let message = format!("v1\n{}\n{}\n{ts}\n-", request.method, url.path());
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.key).map_err(|e| error(e.to_string()))?;
        mac.update(message.as_bytes());
        let sig = URL_SAFE_NO_PAD.encode(
            mac.finalize()
                .into_bytes()
                .first_chunk::<16>()
                .ok_or(SourceError::NotFound)?,
        );
        request = request.header("X-Reader-Sig", format!("v1.{}.{ts}.-.{sig}", self.kid));
        if let Some(pass) = self.pass(now) {
            request = request.header("X-Reader-Pass", pass);
        }
        Ok(request)
    }
}

fn post(endpoint: &str, body: &impl Serialize) -> Result<Request, SourceError> {
    Ok(Request::post(
        format!("{BASE}/api/reader/{endpoint}"),
        serde_json::to_vec(body).map_err(|e| error(e.to_string()))?,
    )
    .header("Content-Type", "application/json; charset=utf-8")
    .header("Origin", BASE))
}

fn decode<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_slice(&response.body).map_err(|e| error(e.to_string()))
}

impl ReiManga {
    async fn guard_post<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        body: &impl Serialize,
        referer: &str,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(xhr(post(endpoint, body)?, referer))
            .await?
            .success()?;
        Ok(decode::<Data<T>>(&response)?.data)
    }

    async fn reader_session(
        &self,
        handoff: &Handoff,
        referer: &str,
        rejected: Option<&Arc<ReaderSession>>,
        challenge: bool,
    ) -> Result<Arc<ReaderSession>, SourceError> {
        let mut cache = self.session.lock().await;
        let now = (self.now)() / 1000;
        let current = cache
            .as_ref()
            .filter(|s| now < s.expires.saturating_sub(60));
        if let Some(session) = current
            && rejected.is_none_or(|r| !Arc::ptr_eq(r, session))
            && (!challenge || session.pass(now).is_some())
        {
            return Ok(Arc::clone(session));
        }
        let updated = if challenge && let Some(session) = current {
            let key = session
                .site_key
                .as_deref()
                .ok_or_else(|| error("Reader check required but no site key given"))?;
            let token = turnstile_token(
                self.view.as_ref(),
                referer,
                key,
                TurnstileOptions::default(),
            )
            .await?;
            let pass: Pass = self
                .guard_post("guard/verify", &json!({"token":token}), referer)
                .await?;
            ReaderSession {
                pass: Some((pass.pass, now.saturating_add(pass.expires_in))),
                ..session.as_ref().clone()
            }
        } else {
            let guard: Guard = self
                .guard_post("guard", &handoff.body(false), referer)
                .await?;
            ReaderSession {
                kid: guard.kid,
                key: URL_SAFE_NO_PAD
                    .decode(guard.key.trim_end_matches('='))
                    .map_err(|e| error(e.to_string()))?,
                offset: guard.now.saturating_sub(now),
                expires: now.saturating_add(guard.expires_in),
                site_key: guard.turnstile_site_key,
                pass: cache.as_ref().and_then(|s| s.pass.clone()),
            }
        };
        let session = Arc::new(updated);
        *cache = Some(Arc::clone(&session));
        drop(cache);
        Ok(session)
    }

    async fn signed<T: DeserializeOwned>(
        &self,
        handoff: &Handoff,
        referer: &str,
        request: Request,
    ) -> Result<T, SourceError> {
        let mut session = self.reader_session(handoff, referer, None, false).await?;
        let mut retried = [false; 2];
        let request = xhr(request, referer);
        loop {
            let response = self
                .net
                .send(session.sign(request.clone(), (self.now)() / 1000)?)
                .await?;
            if response.is_success() {
                return decode(&response);
            }
            let failure = SourceError::Http {
                code: response.code,
            };
            if response.code != 403
                || !response
                    .header("Content-Type")
                    .is_some_and(|s| s.starts_with("application/json"))
            {
                return Err(failure);
            }
            let refusal: Value = decode(&response)?;
            let challenge = *refusal
                .pointer("/error")
                .unwrap_or(&serde_json::Value::Null)
                == "challenge_required";
            if *refusal
                .pointer("/guard")
                .unwrap_or(&serde_json::Value::Null)
                != true
                || std::mem::replace(
                    retried
                        .get_mut(usize::from(challenge))
                        .ok_or_else(|| SourceError::Other("invalid retried index".to_owned()))?,
                    true,
                )
            {
                return Err(failure);
            }
            session = self
                .reader_session(handoff, referer, Some(&session), challenge)
                .await?;
        }
    }

    pub(super) async fn pages(&self, url: &str) -> Result<Vec<Page>, SourceError> {
        let Some(handoff) = self
            .rsc::<Handoff>(url, |v| {
                v["readerNonce"].is_string()
                    && v.pointer("/chapter/chapterId")
                        .unwrap_or(&serde_json::Value::Null)
                        .is_number()
            })
            .await?
        else {
            return Ok(vec![]);
        };
        let token: Data<Token> = self
            .signed(&handoff, url, post("chapter-token", &handoff.body(true))?)
            .await?;
        let request = Request::get(format!(
            "{BASE}/api/chapters/{}/images?server=1",
            handoff.chapter.chapter_id
        ))
        .header("X-Chapter-Token", token.data.token)
        .header("Cache-Control", "no-cache");
        let images: Images = self.signed(&handoff, url, request).await?;
        Ok(images
            .urls()?
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                image_url: Some(image),
                ..Page::default()
            })
            .collect())
    }
}

#[derive(Deserialize)]
struct Images {
    #[serde(default)]
    images: Vec<Image>,
    pack: Option<Pack>,
}
#[derive(Deserialize)]
struct Image {
    image_url: Option<String>,
}
#[derive(Deserialize)]
struct Pack {
    index: Index,
    urls: Vec<String>,
}
#[derive(Deserialize)]
struct Index {
    p: Vec<Vec<u64>>,
    s: Vec<usize>,
}

impl Images {
    fn urls(self) -> Result<Vec<String>, SourceError> {
        let Some(pack) = self.pack else {
            return self
                .images
                .into_iter()
                .map(|i| i.image_url.ok_or_else(|| error("Missing image URL")))
                .collect();
        };
        let mut sizes = pack.index.p.iter();
        let mut urls = vec![];
        for (segment, count) in pack.index.s.into_iter().enumerate() {
            let url = pack
                .urls
                .get(segment)
                .ok_or_else(|| error("Missing pack URL"))?;
            let mut start = 0u64;
            for _ in 0..count {
                let end = sizes
                    .next()
                    .and_then(|p| p.first())
                    .filter(|size| **size > 0)
                    .and_then(|size| start.checked_add(*size))
                    .ok_or_else(|| error("Invalid pack page size"))?;
                urls.push(format!("{url}#{start}-{}", end - 1));
                start = end;
            }
        }
        Ok(urls)
    }
}
