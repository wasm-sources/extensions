use super::*;
use crate::{manga_path, parse};
use ext_common::{
    Net, Request, Response,
    api::{Http, SManga, Source},
    webview_tape::{TapeWebView, WebViewTape},
};
use serde_json::{Value, json};
use std::sync::Arc;
use url::Url;

const URL: &str = "https://www.japscan.foo/manga/book/3/";
struct Document(&'static str);
#[async_trait::async_trait]
impl Http for Document {
    async fn send(&self, req: Request) -> Result<Response, SourceError> {
        Ok(Response {
            url: req.url,
            headers: vec![],
            code: 200,
            body: self.0.as_bytes().to_vec(),
        })
    }
}

fn source(view: &TapeWebView, html: &'static str) -> Japscan {
    Japscan::new(Net::Host(Arc::new(Document(html))), Arc::new(view.clone()))
}

fn reader(strip: bool, results: Vec<Value>) -> Value {
    let driver = if strip {
        scripts::STRIP_DRIVER
    } else {
        scripts::PAGINATED_DRIVER
    };
    let mut steps = vec![
        json!({"call":{"method":"addInitScript","script":hooks(strip)},"outcome":{"Ok":null}}),
        json!({"call":{"method":"loadHtml","baseUrl":URL,"html":restricted("reader")},"outcome":{"Ok":null}}),
        json!({"call":{"method":"evalJs","script":driver},"outcome":{"Ok":"null"}}),
    ];
    for result in results {
        steps.push(json!({"call":{"method":"waitForJs","expression":POLL,"timeoutMs":180_000},"outcome":result}));
    }
    steps.push(json!({"call":{"method":"close"},"outcome":{"Ok":null}}));
    json!({"options":OpenOptions::default().timeout_ms(1_800_000).viewport(1920,16384),"steps":steps})
}

fn page(data: &str) -> Value {
    json!({"Ok":json!({"image":data}).to_string()})
}

fn tape(sessions: &[Value]) -> serde_json::Result<TapeWebView> {
    let tape: WebViewTape = serde_json::from_value(json!({"sessions":sessions}))?;
    Ok(TapeWebView::new(tape))
}

#[tokio::test]
async fn retries_other_mode_and_serves_captured_images() -> Result<(), SourceError> {
    let view = tape(&[
        reader(false, vec![page("mismatch")]),
        reader(
            true,
            vec![page(""), page("data:image/jpeg;base64,YWJj"), page("done")],
        ),
    ])
    .unwrap();
    let s = source(&view, "reader");
    let pages = s.pages("/manga/book/3/").await?;
    assert_eq!(pages.len(), 1);
    let image = s
        .fetch_image(pages.first().expect("expected test fixture entry"), None)
        .await?;
    assert_eq!(image.content_type, "image/jpeg");
    assert_eq!(image.body, b"abc");
    view.verify()
}

#[tokio::test]
async fn reader_failure_closes_session() {
    let view = tape(&[reader(false, vec![json!({"Err":"lost"})])]).unwrap();
    assert!(
        source(&view, "reader")
            .capture_pages(URL, "reader", false)
            .await
            .is_err()
    );
    view.verify().unwrap();
}

#[tokio::test]
async fn captcha_warmup_and_failure_close_both_sessions() {
    let challenge = "window.__captcha = { needed: true }";
    let view = tape(&[
        json!({"options":{"timeoutMs":8000},"steps":[
{"call":{"method":"loadHtml","baseUrl":BASE,"html":challenge},"outcome":{"Ok":null}},
{"call":{"method":"waitForJs","expression":"document.readyState === 'complete' && performance.now() >= 200","timeoutMs":8000},"outcome":{"Ok":"true"}},
{"call":{"method":"close"},"outcome":{"Ok":null}}]}),
        json!({"options":{"timeoutMs":120_000},"steps":[
{"call":{"method":"goto","url":URL,"headers":[],"waitUntil":"LOAD"},"outcome":{"Ok":null}},
{"call":{"method":"waitForJs","expression":READY,"timeoutMs":120_000},"outcome":{"Err":"timeout"}},
{"call":{"method":"close"},"outcome":{"Ok":null}}]}),
    ]).unwrap();
    assert_eq!(
        source(&view, challenge).solve(URL).await,
        Err(SourceError::Other(SOLVE.into()))
    );
    view.verify().unwrap();
}

#[test]
fn visible_chapters_match_slug_and_spoiler_preference() {
    assert_eq!(
        manga_path(&Url::parse(URL).unwrap()).as_deref(),
        Some("/manga/book/")
    );
    let html = r#"<div id="main"><div class="card-body"><h1>Book</h1></div></div>
<div id="list_chapters"><div class="collapse"><div class="list_chapters">
<div hidden><a href="/manga/book/100/">Chapitre 100</a></div>
<a href="/manga/x/3/">Chapitre 3</a><a style="opacity:0.9" data-link="/manga/book/35/">Chapitre 3.5</a>
</div><div class="list_chapters"><span class="badge">RAW</span><a href="/manga/book/2/">Chapitre 2</a></div></div></div>"#;
    let r = Response {
        url: URL.into(),
        headers: vec![],
        code: 200,
        body: html.as_bytes().to_vec(),
    };
    let update = parse::update(SManga::default(), &r, false).unwrap();
    assert_eq!(update.chapters.len(), 1);
    assert_eq!(update.chapters.first().unwrap().url, "/manga/book/35/");
    assert_eq!(
        parse::update(SManga::default(), &r, true)
            .unwrap()
            .chapters
            .len(),
        2
    );
}
