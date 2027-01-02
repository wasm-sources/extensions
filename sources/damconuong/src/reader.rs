use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ext_common::api::{OpenOptions, Page, SourceError, WaitUntil};
use ext_common::webview::with_session;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::DamCoNuong;

pub(crate) const CACHE_HOST: &str = "damconuong-cache.local";
const LOGIN_REQUIRED_MESSAGE: &str =
    "Truyện này cần đăng nhập webview bằng tài khoản phù hợp để xem";
const MAX_DETAIL_LENGTH: usize = 200;
const MAX_CACHED_CHAPTERS: usize = 10;

const CAPTURE_SCRIPT: &str = r#"(async () => {
    const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    let lastError = null;
    const findReader = () => document.querySelector("[data-cipher-path]");
    const collectImages = (root) => {
        const images = [...root.querySelectorAll("img[data-index]")];
        if (!images.length) return null;
        const pages = images
            .sort((a, b) => Number(a.dataset.index) - Number(b.dataset.index))
            .map((img) => img.dataset.src || img.getAttribute("src") || "")
            .filter((src) => /^https?:/.test(src));
        return pages.length ? pages : null;
    };
    const loadImage = async (src) => {
        const response = await fetch(src);
        if (!response.ok) throw new Error("image " + response.status);
        const url = URL.createObjectURL(await response.blob());
        try {
            return await new Promise((resolve, reject) => {
                const img = new Image();
                img.onload = () => resolve(img);
                img.onerror = () => reject(new Error("image load failed"));
                img.src = url;
            });
        } finally {
            URL.revokeObjectURL(url);
        }
    };
    const paintPage = async (reader, page) => {
        const img = await loadImage(page.src);
        const canvas = document.createElement("canvas");
        await reader.paint(canvas, img, page.key);
        if (!canvas.width || !canvas.height) throw new Error("paint produced an empty canvas");
        return canvas.toDataURL("image/webp", 0.9);
    };
    const readCipher = async (root) => {
        const decoder = root.dataset.cipherDecoder;
        const path = root.dataset.cipherPath;
        if (!decoder || !path) return null;
        const module = await import(new URL(decoder, document.baseURI).href);
        const reader = module.default;
        if (!reader || typeof reader.open !== "function") {
            lastError = "decoder has no open()";
            return null;
        }
        const pages = await reader.open(path, async (suffix) => {
            const resp = await fetch(new URL(suffix, document.baseURI).href);
            if (!resp.ok) throw new Error("fetch " + resp.status);
            return await resp.json();
        });
        if (!Array.isArray(pages) || !pages.length) {
            lastError = "decoder returned no pages";
            return null;
        }
        const entries = pages.map((page) => ({
            src: String((page && page.src) || ""),
            key: (page && page.key) || null,
        }));
        if (!entries.some((entry) => entry.key)) {
            return entries.map((entry) => ({ src: entry.src, data: null }));
        }
        if (typeof reader.paint !== "function") {
            lastError = "decoder has no paint()";
            return null;
        }
        const out = [];
        for (const entry of entries) {
            if (!entry.src || !entry.key) {
                out.push({ src: entry.src, data: null });
            } else {
                out.push({ src: entry.src, data: await paintPage(reader, entry) });
            }
        }
        return out;
    };
    for (let i = 0; i < 10; i++) {
        try {
            const root = findReader();
            if (root && root.dataset.cipherDecoder && root.dataset.cipherPath) {
                const cipher = await readCipher(root);
                if (cipher) return JSON.stringify({ phase: "done", p: cipher });
            } else {
                const pages = collectImages(document);
                if (pages) return JSON.stringify({ phase: "done", p: pages.map((src) => ({ src, data: null })) });
            }
        } catch (e) {
            if (e && e.code === "login_required") return JSON.stringify({ error: "login" });
            lastError = String((e && e.message) || e);
        }
        await sleep(800);
    }
    return JSON.stringify({ error: "empty", detail: lastError });
})()"#;

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Deserialize)]
struct CaptureEntry {
    src: Option<String>,
    data: Option<String>,
}

#[derive(Deserialize)]
struct CaptureResult {
    #[serde(rename = "p")]
    pages: Option<Vec<CaptureEntry>>,
    error: Option<String>,
    detail: Option<String>,
}

pub(crate) struct PageCache {
    chapters: Mutex<HashMap<String, Vec<Page>>>,
    images: Mutex<HashMap<String, Vec<u8>>>,
}

impl Default for PageCache {
    fn default() -> Self {
        Self {
            chapters: Mutex::new(HashMap::new()),
            images: Mutex::new(HashMap::new()),
        }
    }
}

impl PageCache {
    pub(crate) async fn get_image(&self, key: &str) -> Option<Vec<u8>> {
        self.images.lock().await.get(key).cloned()
    }

    async fn put_image(&self, key: String, bytes: Vec<u8>) {
        self.images.lock().await.insert(key, bytes);
    }
}

fn decode_data_uri(data_uri: &str) -> Option<Vec<u8>> {
    let (_, encoded) = data_uri.split_once(',')?;
    let cleaned: String = encoded.split_ascii_whitespace().collect();
    STANDARD
        .decode(&cleaned)
        .or_else(|_| STANDARD_NO_PAD.decode(&cleaned))
        .ok()
}

fn unwrap_eval_json(raw: &str) -> Result<CaptureResult, SourceError> {
    if let Ok(inner) = serde_json::from_str::<String>(raw) {
        return serde_json::from_str(&inner).map_err(|error| SourceError::Other(error.to_string()));
    }
    serde_json::from_str(raw).map_err(|error| SourceError::Other(error.to_string()))
}

impl DamCoNuong {
    pub(crate) async fn capture_pages(&self, chapter_path: &str) -> Result<Vec<Page>, SourceError> {
        let segments: Vec<&str> = chapter_path.trim_start_matches('/').split('/').collect();
        if segments.get(1).is_none_or(|s| s.is_empty())
            || segments.get(2).is_none_or(|s| s.is_empty())
        {
            return Err(SourceError::Other(format!(
                "Invalid chapter url: {chapter_path}"
            )));
        }

        let chapter_url = format!("{}{chapter_path}", self.base_url());
        let cached = self.cache.chapters.lock().await.get(&chapter_url).cloned();
        if let Some(cached) = cached {
            return Ok(cached);
        }

        let options = OpenOptions::default().timeout_ms(60_000);
        let raw = with_session(self.webview.as_ref(), options, |session| {
            let target = chapter_url.clone();
            async move {
                session.goto(&target, &[], WaitUntil::Load).await?;
                session.eval_js(CAPTURE_SCRIPT).await
            }
        })
        .await?;

        let result = unwrap_eval_json(&raw)?;
        if result.error.as_deref() == Some("login") {
            return Err(SourceError::Other(LOGIN_REQUIRED_MESSAGE.into()));
        }
        if let Some(error) = result.error {
            let detail = result.detail.map_or_default(|text| {
                let truncated: String = text.chars().take(MAX_DETAIL_LENGTH).collect();
                format!(" ({truncated})")
            });
            return Err(SourceError::Other(format!(
                "Không tải được danh sách ảnh: {error}{detail}"
            )));
        }

        let entries = result.pages.unwrap_or_default();
        if entries.is_empty() {
            return Err(SourceError::Other(
                "Không tìm thấy ảnh của chương này".into(),
            ));
        }

        let session_tag = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut pages = Vec::new();
        for (index, entry) in entries.into_iter().enumerate() {
            let image_url = if let Some(data_uri) = entry.data {
                let Some(bytes) = decode_data_uri(&data_uri) else {
                    continue;
                };
                let key = format!("{session_tag}-{index}.bin");
                self.cache.put_image(key.clone(), bytes).await;
                format!("https://{CACHE_HOST}/{key}")
            } else if let Some(src) = entry.src.filter(|s| !s.trim().is_empty()) {
                src
            } else {
                continue;
            };
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: image_url.clone(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        if pages.is_empty() {
            return Err(SourceError::Other(
                "Không tìm thấy ảnh của chương này".into(),
            ));
        }

        let mut chapters = self.cache.chapters.lock().await;
        if chapters.len() >= MAX_CACHED_CHAPTERS
            && let Some(first_key) = chapters.keys().next().cloned()
        {
            chapters.remove(&first_key);
        }
        chapters.insert(chapter_url, pages.clone());
        drop(chapters);
        Ok(pages)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;

    use ext_common::Net;
    use ext_common::api::{SChapter, Source};
    use ext_common::webview_tape::{TapeWebView, WebViewTape};
    use serde_json::json;

    use super::CAPTURE_SCRIPT;
    use crate::DamCoNuong;

    fn webview_tape(url: &str, payload: &str) -> Result<TapeWebView, Box<dyn std::error::Error>> {
        let result = serde_json::to_string(payload)?;
        let tape: WebViewTape = serde_json::from_value(json!({
            "sessions": [{
                "options": { "timeoutMs": 60_000 },
                "steps": [
                    {
                        "call": { "method": "goto", "url": url, "headers": [], "waitUntil": "LOAD" },
                        "outcome": { "Ok": null }
                    },
                    {
                        "call": { "method": "evalJs", "script": CAPTURE_SCRIPT },
                        "outcome": { "Ok": result }
                    },
                    {
                        "call": { "method": "close" },
                        "outcome": { "Ok": null }
                    }
                ]
            }]
        }))?;
        Ok(TapeWebView::new(tape))
    }

    #[tokio::test]
    async fn webview_resolves_plain_and_painted_pages() -> Result<(), Box<dyn std::error::Error>> {
        let payload = json!({
            "phase": "done",
            "p": [
                { "src": "https://cdn.example/1.webp", "data": null },
                { "src": "https://cdn.example/2.webp", "data": "data:image/webp;base64,UklGRg==" }
            ]
        })
        .to_string();
        let webview = Arc::new(webview_tape(
            "https://damconuong.cafe/truyen/demo/chapter-1",
            &payload,
        )?);
        let source = DamCoNuong::new(
            Net::Tape("unused".into()),
            Arc::<TapeWebView>::clone(&webview),
            Arc::new(|| 0),
        );
        let chapter = SChapter {
            url: "/truyen/demo/chapter-1".into(),
            ..SChapter::default()
        };
        let pages = source.page_list(&chapter).await?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().and_then(|page| page.image_url.as_deref()),
            Some("https://cdn.example/1.webp")
        );
        let cached_url = pages
            .get(1)
            .and_then(|page| page.image_url.as_deref())
            .ok_or("missing second page")?;
        assert!(cached_url.starts_with("https://damconuong-cache.local/"));
        let fetched = source.fetch_thumbnail(cached_url).await?;
        assert_eq!(fetched.body, b"RIFF");
        webview.verify()?;
        Ok(())
    }

    #[tokio::test]
    async fn webview_surfaces_login_required_error() -> Result<(), Box<dyn std::error::Error>> {
        let payload = json!({ "error": "login" }).to_string();
        let webview = Arc::new(webview_tape(
            "https://damconuong.cafe/truyen/demo/chapter-2",
            &payload,
        )?);
        let source = DamCoNuong::new(
            Net::Tape("unused".into()),
            Arc::<TapeWebView>::clone(&webview),
            Arc::new(|| 0),
        );
        let chapter = SChapter {
            url: "/truyen/demo/chapter-2".into(),
            ..SChapter::default()
        };
        let err = source
            .page_list(&chapter)
            .await
            .err()
            .ok_or("expected login error")?;
        assert!(err.to_string().contains("đăng nhập"));
        webview.verify()?;
        Ok(())
    }
}
