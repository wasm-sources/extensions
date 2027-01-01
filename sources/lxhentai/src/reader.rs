use super::{Fetch, LXManga};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use ext_common::{
    Request, Response,
    api::{Page, SourceError},
    webview::{TurnstileOptions, turnstile_token},
};
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::{Value, json};
use std::hash::{BuildHasher, RandomState};

fn field(s: &str, pattern: &str) -> Option<String> {
    Some(
        Regex::new(pattern)
            .ok()?
            .captures(s)?
            .get(1)?
            .as_str()
            .into(),
    )
}

fn xor(bytes: &[u8], key: &[u8]) -> String {
    let out = bytes
        .iter()
        .zip(key.iter().cycle())
        .map(|(a, b)| a ^ b)
        .collect::<Vec<_>>();
    String::from_utf8_lossy(&out).into_owned()
}

fn layer(array: &str) -> Option<String> {
    let mut quotes = array.split('"');
    quotes.next()?;
    if quotes.next()?.len() > 512 || quotes.next().is_none() {
        return None;
    }
    let hex = array.replace(['"', ',', ' ', '\t', '\n', '\r'], "");
    if hex.len() < 66 || !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    Some(xor(bytes.get(32..)?, bytes.get(..32)?))
}

struct Viewer {
    key: String,
    options: TurnstileOptions,
}

fn viewer(html: &str) -> Option<Viewer> {
    let arrays = Regex::new(r"var\s+_\w+\s*=\s*\[").ok()?;
    let mut candidates = vec![html.to_owned()];
    for _ in 0..4 {
        let mut next = vec![];
        for s in candidates {
            if let Some(key) = field(&s, r#"__lxMfkey\s*=\s*"([^"]+)""#) {
                return Some(Viewer {
                    key: key.replace(r"\/", "/"),
                    options: TurnstileOptions {
                        action: field(&s, r#"__lxTsAction\s*=\s*"([^"]+)""#),
                        c_data: field(&s, r#"__lxTsNonce\s*=\s*"([^"]+)""#),
                        ..TurnstileOptions::default()
                    },
                });
            }
            let mut rest = s.as_str();
            while let Some(start) = arrays.find(rest) {
                let Some((array, tail)) = rest[start.end()..].split_once(']') else {
                    break;
                };
                if let Some(decoded) = layer(array) {
                    next.push(decoded);
                }
                rest = tail;
            }
        }
        candidates = next;
    }
    None
}

fn component(html: &str) -> Option<Value> {
    let doc = Html::parse_document(html);
    doc.select(&Selector::parse(r"[wire\:initial-data]").ok()?)
        .filter_map(|e| serde_json::from_str::<Value>(e.attr("wire:initial-data")?).ok())
        .find(|c| {
            *c.pointer("/fingerprint/name")
                .unwrap_or(&serde_json::Value::Null)
                == "chapter-viewer-images"
                && c["serverMemo"].is_object()
        })
}

fn json_error(e: &serde_json::Error) -> SourceError {
    SourceError::Other(e.to_string())
}

fn decoded(payload: &str, key: &str) -> Result<Option<Value>, SourceError> {
    let data = payload.split_ascii_whitespace().collect::<String>();
    let Ok(bytes) = STANDARD
        .decode(&data)
        .or_else(|_| STANDARD_NO_PAD.decode(data))
    else {
        return Ok(None);
    };
    serde_json::from_str(&xor(&bytes, key.as_bytes()))
        .map(Some)
        .map_err(|e| json_error(&e))
}

fn token(r: &Response, key: &str) -> Result<Option<String>, SourceError> {
    if !r.is_success() {
        return Ok(None);
    }
    let data: Value = serde_json::from_slice(&r.body).map_err(|e| json_error(&e))?;
    if *data.pointer("/is_bot").unwrap_or(&serde_json::Value::Null) != false {
        return Ok(None);
    }
    if let Some(t) = data
        .pointer("/action_token")
        .unwrap_or(&serde_json::Value::Null)
        .as_str()
        .filter(|s| !s.is_empty())
    {
        return Ok(Some(t.into()));
    }
    let Some(e) = data
        .pointer("/e")
        .unwrap_or(&serde_json::Value::Null)
        .as_str()
    else {
        return Ok(None);
    };
    Ok(decoded(e, key)?.and_then(|v| {
        v.pointer("/at")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
            .map(str::to_owned)
    }))
}

fn xhr(req: Request, chapter: &str, csrf: &str, base: &str, livewire: bool) -> Request {
    let req = if livewire {
        req.header("Accept", "text/html, application/xhtml+xml")
            .header("X-Livewire", "true")
    } else {
        req.header("Accept", "application/json")
    };
    req.header("Content-Type", "application/json")
        .header("X-CSRF-TOKEN", csrf)
        .header("Origin", base)
        .header("Referer", chapter)
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Site", "same-origin")
        .header("Priority", "u=1, i")
}

fn event_id() -> String {
    let random = RandomState::new();
    (0..7)
        .filter_map(|i| char::from_digit(u32::try_from(random.hash_one(i) % 36).ok()?, 36))
        .collect()
}

fn chunk(images: &mut Vec<String>, manifest: &Value) -> Option<String> {
    let urls = manifest["u"].as_array().map_or(&[][..], Vec::as_slice);
    let count = manifest["k"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(urls.len());
    if manifest["m"] != 1 {
        images.clear();
    }
    let flags = manifest.get("f");
    for (i, url) in urls.iter().take(count).enumerate() {
        let flag = flags
            .and_then(|values| values.get(i))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if flag & 1 == 0
            && let Some(url) = url.as_str()
        {
            images.push(url.into());
        }
    }
    manifest["n"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl LXManga {
    fn site(&self, html: &str) -> String {
        let mut cache = self
            .site_key
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(key) = field(html, r"var\s+recaptcha\s*=\s*'([^']+)'") {
            *cache = key;
        }
        cache.clone()
    }

    async fn action(
        &self,
        chapter: &str,
        csrf: &str,
        site: &str,
        viewer: &Viewer,
        kid: Option<&str>,
    ) -> Result<String, SourceError> {
        let base = self.base();
        let mut url = format!("{base}/get_token");
        if let Some(kid) = kid.filter(|s| !s.is_empty()) {
            url.push_str("?kid=");
            url.push_str(kid);
        }
        let r = self
            .send(xhr(Request::get(&url), chapter, csrf, &base, false))
            .await?;
        if let Some(t) = token(&r, &viewer.key)? {
            return Ok(t);
        }
        if site.is_empty() {
            return Ok(String::new());
        }
        let t =
            turnstile_token(self.webview.as_ref(), chapter, site, viewer.options.clone()).await?;
        let req = Request::post(
            url,
            json!({"cf-turnstile-response":t}).to_string().into_bytes(),
        );
        let r = self.send(xhr(req, chapter, csrf, &base, false)).await?;
        Ok(token(&r, &viewer.key)?.unwrap_or_default())
    }

    async fn images(
        &self,
        chapter: &str,
        csrf: &str,
        c: &Value,
        action: &str,
        key: &str,
    ) -> Result<Vec<String>, SourceError> {
        let base = self.base();
        let mut images = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let message = json!({
                "fingerprint": c["fingerprint"],
                "serverMemo": c["serverMemo"],
                "updates": [{
                    "type": "fireEvent",
                    "payload": {
                        "id": event_id(),
                        "event": "lxViewerImagesUnlock",
                        "params": [action, cursor, "v2"]
                    }
                }]
            });
            let req = Request::post(
                format!("{base}/livewire/message/chapter-viewer-images"),
                message.to_string().into_bytes(),
            );
            let r = self
                .send(xhr(req, chapter, csrf, &base, true))
                .await?
                .success()?;
            let data: Value = serde_json::from_slice(&r.body).map_err(|e| json_error(&e))?;
            let Some(payload) = data
                .pointer("/effects/dispatches")
                .unwrap_or(&serde_json::Value::Null)
                .as_array()
                .and_then(|ds| ds.iter().find(|d| d["event"] == "lx:srcs"))
                .and_then(|d| {
                    d.pointer("/data/data")
                        .unwrap_or(&serde_json::Value::Null)
                        .as_str()
                })
            else {
                break;
            };
            let Some(manifest) = decoded(payload, key)? else {
                break;
            };
            cursor = chunk(&mut images, &manifest);
            if cursor.is_none() {
                break;
            }
        }
        Ok(images)
    }

    async fn attempt(&self, chapter: &str) -> Result<Vec<Page>, SourceError> {
        let html = self.get(chapter, Fetch::Document).await?.text();
        let viewer =
            viewer(&html).ok_or_else(|| SourceError::Other("Không giải mã được viewer".into()))?;
        let c = component(&html)
            .ok_or_else(|| SourceError::Other("Không tìm thấy component ảnh".into()))?;
        let csrf = field(&html, r"var\s+csrf_token\s*=\s*'([^']+)'").unwrap_or_default();
        let action = self
            .action(
                chapter,
                &csrf,
                &self.site(&html),
                &viewer,
                c.pointer("/serverMemo/data/manifestKid")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str(),
            )
            .await?;
        let images = self
            .images(chapter, &csrf, &c, &action, &viewer.key)
            .await?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(i, image)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: format!("{chapter}#{action}"),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    pub(super) async fn pages(&self, path: &str) -> Result<Vec<Page>, SourceError> {
        let chapter = format!("{}{path}", self.base());
        let mut error = SourceError::Other("Không tải được danh sách trang".into());
        for _ in 0..2 {
            match self.attempt(&chapter).await {
                Ok(pages) if !pages.is_empty() => return Ok(pages),
                Err(e) => error = e,
                Ok(_) => (),
            }
        }
        Err(error)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests.rs"]
mod tests;
