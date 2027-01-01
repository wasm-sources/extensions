use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;

use ext_common::api::{Http, OpenOptions};
use ext_common::webview_tape::{
    TapeWebView, WebViewCall as Call, WebViewSessionTranscript, WebViewStep, WebViewTape,
};
use serde_json::json;

use super::*;

const PAGE: &str = "https://japscan.st/manga/test/1/1";
const CHALLENGE: &str = r#"<div class="cf-turnstile" data-sitekey="site-key"></div>"#;
const READY: &str =
    r#"<img data-page-img src="/cdn/new?e=2000"><script id="reader-history">{"pages":2}</script>"#;
const VERIFY: &str = "/api/verify-turnstile";
const FIRST: &str = "/manga/test/1/1";

struct Mock(StdMutex<VecDeque<(&'static str, &'static str)>>);

#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (path, data) = self.0.lock().unwrap().pop_front().unwrap();
        assert_eq!(request.url, format!("https://japscan.st{path}"));
        if path == VERIFY {
            assert_eq!(request.method, "POST");
            assert_eq!(request.body.unwrap(), br#"{"token":"tok-123"}"#);
            assert!(
                request
                    .headers
                    .iter()
                    .any(|(k, v)| k == "Referer" && v == PAGE)
            );
        } else {
            assert_eq!(request.method, "GET");
        }
        Ok(Response {
            code: 200,
            url: request.url,
            headers: vec![("Content-Type".into(), "image/jpeg".into())],
            body: data.as_bytes().into(),
        })
    }
}

fn source(view: &TapeWebView, steps: Vec<(&'static str, &'static str)>) -> CrunchyScanSt {
    CrunchyScanSt::new(
        sites::site("japscanst").unwrap(),
        Net::Host(Arc::new(Mock(StdMutex::new(steps.into())))),
        Arc::new(view.clone()),
        Arc::new(|| 1_000_000),
    )
}

fn challenge(outcome: Result<&str, &str>) -> TapeWebView {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a=null;if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    TapeWebView::new(WebViewTape {
        sessions: vec![WebViewSessionTranscript {
            options: OpenOptions::default().timeout_ms(120_000),
            open_error: None,
            steps: vec![
                WebViewStep {
                    call: Call::LoadHtml {
                        base_url: PAGE.into(),
                        html: expected_html.into(),
                    },
                    outcome: Ok(json!(null)),
                },
                WebViewStep {
                    call: Call::WaitForJs {
                        expression: "window.__turnstileResult || null".into(),
                        timeout_ms: 120_000,
                    },
                    outcome: outcome.map(|v| json!(v)).map_err(str::to_owned),
                },
                WebViewStep {
                    call: Call::Close,
                    outcome: Ok(json!(null)),
                },
            ],
        }],
    })
}

fn chapter() -> SChapter {
    SChapter {
        url: "/manga/test/1".into(),
        ..SChapter::default()
    }
}

#[tokio::test]
async fn verification_retries_once_and_shares_the_session() -> Result<(), SourceError> {
    let view = challenge(Ok(r#"{"ok":"tok-123"}"#));
    let engine = source(
        &view,
        vec![
            (FIRST, CHALLENGE),
            (VERIFY, r#"{"ok":true}"#),
            (FIRST, READY),
            ("/manga/test/1/2", CHALLENGE),
            ("/manga/test/1/2", READY),
        ],
    );
    let pages = engine.page_list(&chapter()).await?;
    assert_eq!(pages.len(), 2);
    assert_eq!(
        pages
            .first()
            .expect("expected test fixture entry")
            .image_url
            .as_deref(),
        Some("https://japscan.st/cdn/new?e=2000#/manga/test/1/1")
    );
    assert_eq!(
        pages.get(1).expect("expected test fixture entry").image_url,
        None
    );
    assert_eq!(
        engine
            .image_url(pages.get(1).expect("expected test fixture entry"))
            .await?,
        "https://japscan.st/cdn/new?e=2000#/manga/test/1/2"
    );
    view.verify()
}

#[tokio::test]
async fn refused_verification_and_repeated_challenge_stop() {
    for steps in [
        vec![(FIRST, CHALLENGE), (VERIFY, r#"{"ok":false}"#)],
        vec![
            (FIRST, CHALLENGE),
            (VERIFY, r#"{"ok":true}"#),
            (FIRST, CHALLENGE),
        ],
    ] {
        let view = challenge(Ok(r#"{"ok":"tok-123"}"#));
        let result = source(&view, steps).page_list(&chapter()).await;
        assert!(
            matches!(result,Err(SourceError::Other(message)) if message=="Vérification refusée, réessayez")
        );
        view.verify().unwrap();
    }
}

#[tokio::test]
async fn session_closes_on_token_and_browser_errors() {
    for outcome in [Ok(r#"{"err":"timeout"}"#), Err("browser disconnected")] {
        let view = challenge(outcome);
        assert!(
            source(&view, vec![(FIRST, CHALLENGE)])
                .page_list(&chapter())
                .await
                .is_err()
        );
        view.verify().unwrap();
    }
}

#[tokio::test]
async fn refreshes_at_margin_and_strips_fragments() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let engine = source(
        &view,
        vec![
            (FIRST, READY),
            ("/cdn/new?e=2000", "new"),
            ("/cdn/old?e=1031", "old"),
        ],
    );
    for (expiry, expected) in [(1030, "new"), (1031, "old")] {
        let page = Page {
            index: 0,
            url: PAGE.into(),
            image_url: Some(format!("https://japscan.st/cdn/old?e={expiry}#{FIRST}")),
            music_key: None,
        };
        assert_eq!(
            engine.fetch_image(&page, None).await?.body,
            expected.as_bytes()
        );
    }
    view.verify()
}

#[tokio::test]
async fn deep_links_require_matching_host_and_chapters() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let engine = source(
        &view,
        vec![
            ("/manga/test", "<h1>Test</h1><a data-chapter-slug></a>"),
            ("/manga/test", "<h1>Missing</h1>"),
        ],
    );
    assert!(!engine.is_resolvable("https://other.st/manga/test").await?);
    assert!(!engine.is_resolvable("https://japscan.st/manga").await?);
    let result = engine.search(1, PAGE, &[]).await?;
    assert_eq!(
        result
            .mangas
            .first()
            .expect("expected test fixture entry")
            .url,
        "/manga/test"
    );
    assert!(matches!(
        engine.resolve(PAGE).await,
        Err(SourceError::NotFound)
    ));
    view.verify()
}
