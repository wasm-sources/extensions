use ext_common::api::{OpenOptions, Page, SourceError, WaitUntil};
use ext_common::webview::with_session;
use serde::Deserialize;

use crate::DuaLeoTruyen;

const CAPTURE_SCRIPT: &str = r#"(async () => {
    const SLOT_SELECTOR = "img, canvas";
    const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    const startedAt = Date.now();
    const isHttp = (value) => typeof value === "string" && /^https?:\/\//i.test(value);
    const classTokens = (element) => (element.className || "").toString().split(/\s+/).filter(Boolean);
    const signatureOf = (element) => element.tagName + "|" + classTokens(element).sort().join(" ");
    const isVisible = (element) => {
        const style = getComputedStyle(element);
        if (style.display === "none" || style.visibility === "hidden" || style.opacity === "0") return false;
        const rect = element.getBoundingClientRect();
        return rect.width > 0 && rect.height > 0;
    };
    const findContainer = () => {
        let best = null;
        let bestCount = 1;
        document.querySelectorAll(SLOT_SELECTOR).forEach((element) => {
            const parent = element.parentElement;
            if (!parent || parent === document.body || parent === document.documentElement) return;
            const count = parent.querySelectorAll(SLOT_SELECTOR).length;
            if (count > bestCount) {
                best = parent;
                bestCount = count;
            }
        });
        return best;
    };
    const resolvedUrl = (element) => {
        let fallback = null;
        for (const name of Object.getOwnPropertyNames(element)) {
            let value;
            try { value = element[name]; } catch (e) { continue; }
            if (value instanceof URL && isHttp(value.href)) value = value.href;
            if (!isHttp(value)) continue;
            if (/url/i.test(name)) return value;
            fallback = fallback || value;
        }
        if (fallback) return fallback;
        const names = element.getAttributeNames();
        const ordered = names.filter((n) => n === "src" || n === "srcset")
            .concat(names.filter((n) => n !== "src" && n !== "srcset"));
        for (const name of ordered) {
            const value = element.getAttribute(name);
            if (name === "srcset") {
                const first = (value || "").split(",")[0].trim().split(/\s+/)[0];
                if (isHttp(first)) return first;
            } else if (isHttp(value)) {
                return value;
            }
        }
        return null;
    };
    const pageSlots = (container) => {
        const groups = new Map();
        const slots = Array.from(container.querySelectorAll(SLOT_SELECTOR));
        slots.forEach((element) => {
            if (!isVisible(element)) return;
            const signature = signatureOf(element);
            groups.set(signature, (groups.get(signature) || 0) + 1);
        });
        return slots.filter((element) => isVisible(element) && (groups.get(signatureOf(element)) || 0) > 1);
    };
    try {
        let container = null;
        while (!container && Date.now() - startedAt < 45000) {
            container = findContainer();
            if (!container) await sleep(100);
        }
        if (!container) return JSON.stringify({ ok: false, error: "reader container not found" });
        const slots = pageSlots(container);
        if (!slots.length) return JSON.stringify({ ok: false, error: "reader has no page slots" });
        for (const element of slots) {
            if (Date.now() - startedAt > 45000) break;
            if (resolvedUrl(element)) continue;
            element.scrollIntoView({ block: "center" });
            const waitedAt = Date.now();
            while (!resolvedUrl(element) && Date.now() - waitedAt < 5000) {
                await sleep(100);
            }
            await sleep(120);
        }
        const finalContainer = findContainer() || container;
        const pages = [];
        for (const element of pageSlots(finalContainer)) {
            const url = resolvedUrl(element);
            if (url) pages.push(url.startsWith("http://") ? "https://" + url.slice(7) : url);
        }
        if (!pages.length) return JSON.stringify({ ok: false, error: "no pages resolved" });
        return JSON.stringify({ ok: true, payload: { pages } });
    } catch (error) {
        return JSON.stringify({ ok: false, error: (error && error.message) || String(error) });
    }
})()"#;

#[derive(Deserialize)]
struct CaptureResult {
    #[serde(default)]
    ok: bool,
    payload: Option<CapturePayload>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct CapturePayload {
    #[serde(default)]
    pages: Vec<String>,
}

fn unwrap_eval_json(raw: &str) -> Result<CaptureResult, SourceError> {
    if let Ok(inner) = serde_json::from_str::<String>(raw) {
        return serde_json::from_str(&inner).map_err(|error| SourceError::Other(error.to_string()));
    }
    serde_json::from_str(raw).map_err(|error| SourceError::Other(error.to_string()))
}

impl DuaLeoTruyen {
    pub(crate) async fn capture_pages(&self, chapter_path: &str) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{}{chapter_path}", self.base_url());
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
        if !result.ok {
            return Err(SourceError::Other(
                result.error.unwrap_or_else(|| "capture failed".into()),
            ));
        }
        let pages = result.payload.map_or_else(Vec::new, |p| p.pages);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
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
    use crate::DuaLeoTruyen;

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
    async fn webview_resolves_chapter_pages() -> Result<(), Box<dyn std::error::Error>> {
        let payload = json!({
            "ok": true,
            "payload": {
                "pages": [
                    "https://img.example/page-1.webp",
                    "https://img.example/page-2.webp"
                ]
            }
        })
        .to_string();
        let webview = Arc::new(webview_tape(
            "https://dualeotruyenil.com/truyen-tranh/demo/chapter-1",
            &payload,
        )?);
        let source = DuaLeoTruyen::new(
            Net::Tape("unused".into()),
            Arc::<TapeWebView>::clone(&webview),
            Arc::new(|| 0),
        );
        let chapter = SChapter {
            url: "/truyen-tranh/demo/chapter-1".into(),
            ..SChapter::default()
        };
        let pages = source.page_list(&chapter).await?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().and_then(|page| page.image_url.as_deref()),
            Some("https://img.example/page-1.webp")
        );
        assert_eq!(
            pages.get(1).and_then(|page| page.image_url.as_deref()),
            Some("https://img.example/page-2.webp")
        );
        webview.verify()?;
        Ok(())
    }

    #[tokio::test]
    async fn webview_surfaces_capture_error() -> Result<(), Box<dyn std::error::Error>> {
        let payload = json!({
            "ok": false,
            "error": "reader container not found"
        })
        .to_string();
        let webview = Arc::new(webview_tape(
            "https://dualeotruyenil.com/truyen-tranh/demo/chapter-2",
            &payload,
        )?);
        let source = DuaLeoTruyen::new(
            Net::Tape("unused".into()),
            Arc::<TapeWebView>::clone(&webview),
            Arc::new(|| 0),
        );
        let chapter = SChapter {
            url: "/truyen-tranh/demo/chapter-2".into(),
            ..SChapter::default()
        };
        let err = source
            .page_list(&chapter)
            .await
            .err()
            .ok_or("expected capture error")?;
        assert!(err.to_string().contains("reader container not found"));
        webview.verify()?;
        Ok(())
    }
}
