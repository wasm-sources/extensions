use super::*;
use ext_common::api::Http;
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;

const ACCESS: &str = "/api/mangas/reader-access";
const PAGES: &str = "/api/mangas/reader-pages?slug=book&capitulo=2&offset=0&limit=100&offset=0";
const CHALLENGE: &str = r#"{"ok":false,"challenge":true,"sitekey":"site-key"}"#;
const GRANTED: &str = r#"{"ok":true}"#;
const BATCH: &str = r#"{"items":[{"orden":1,"imagen_url":"https://cdn.codearctraducciones.com/a?access=new"}],"total":1}"#;

type Reply = (&'static str, u16, String);
struct Mock(StdMutex<VecDeque<Reply>>);

#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (path, code, body) = self.0.lock().unwrap().pop_front().unwrap();
        let header = |key: &str| {
            request
                .headers
                .iter()
                .find(|p| p.0 == key)
                .map(|p| p.1.as_str())
        };
        let url = if path.starts_with('/') {
            format!("{BASE}{path}")
        } else {
            path.into()
        };
        assert_eq!(url, request.url);
        assert_eq!(
            header("Referer"),
            Some("https://mangas.codearctraducciones.com/")
        );
        if path == ACCESS {
            assert_eq!(request.method, "POST");
            assert_eq!(header("X-Codearc-Reader"), Some("1"));
            assert_eq!(header("Origin"), Some(BASE));
            let data: Value = serde_json::from_slice(&request.body.unwrap()).unwrap();
            assert_eq!(
                data,
                if code == 201 {
                    json!({"token":"result"})
                } else {
                    json!({})
                }
            );
        } else {
            assert_eq!(request.method, "GET");
            if path.ends_with("?_rsc") {
                assert_eq!(header("RSC"), Some("1"));
            }
        }
        Ok(Response {
            url,
            code,
            body: body.into_bytes(),
            headers: vec![],
        })
    }
}

fn source(view: &TapeWebView, replies: Vec<(&'static str, u16, &str)>) -> CodeArc {
    CodeArc::new(
        Net::Host(Arc::new(Mock(StdMutex::new(
            replies
                .into_iter()
                .map(|(path, code, body)| (path, code, body.to_owned()))
                .collect(),
        )))),
        Arc::new(view.clone()),
        || 100_000,
    )
}

fn chapter() -> SChapter {
    SChapter {
        url: "/reader/book/2/cascade".into(),
        ..SChapter::default()
    }
}

fn challenge(outcome: &Value) -> TapeWebView {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a="reader";if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    let tape: WebViewTape = serde_json::from_value(json!({
        "sessions": [{
            "options": {"timeoutMs": 120_000},
            "steps": [
                {"call": {"method": "loadHtml", "baseUrl": format!("{BASE}{}", chapter().url),
                    "html": expected_html}, "outcome": {"Ok": null}},
                {"call": {"method": "waitForJs", "expression": "window.__turnstileResult || null",
                    "timeoutMs": 120_000}, "outcome": outcome},
                {"call": {"method": "close"}, "outcome": {"Ok": null}}
            ]
        }]
    }))
    .unwrap();
    TapeWebView::new(tape)
}

#[tokio::test]
async fn verifies_turnstile_then_renews_access_on_forbidden() -> Result<(), SourceError> {
    let view = challenge(&json!({"Ok":r#"{"ok":"result"}"#}));
    let src = source(
        &view,
        vec![
            (ACCESS, 403, CHALLENGE),
            (ACCESS, 201, GRANTED),
            (PAGES, 200, BATCH),
            (PAGES, 403, r#"{"error":"READER_ACCESS_REQUIRED"}"#),
            (ACCESS, 200, GRANTED),
            (PAGES, 200, BATCH),
        ],
    );
    let pages = src.page_list(&chapter()).await?;
    assert_eq!(pages.first().expect("expected test fixture entry").index, 0);
    assert_eq!(
        pages
            .first()
            .expect("expected test fixture entry")
            .image_url
            .as_deref(),
        Some("https://cdn.codearctraducciones.com/a?access=new")
    );
    assert_eq!(src.page_list(&chapter()).await?, pages);
    view.verify()
}

#[tokio::test]
async fn closes_session_on_challenge_errors() -> Result<(), SourceError> {
    for (outcome, expected) in [
        (
            json!({"Ok":r#"{"err":"expired"}"#}),
            "Captcha Failed! (code: expired)",
        ),
        (json!({"Err":"timeout"}), "timeout"),
    ] {
        let view = challenge(&outcome);
        let src = source(&view, vec![(ACCESS, 403, CHALLENGE)]);
        assert_eq!(
            src.page_list(&chapter()).await.unwrap_err().to_string(),
            expected
        );
        view.verify()?;
    }
    Ok(())
}

#[tokio::test]
async fn refreshes_expired_image_and_reuses_batch() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let fresh = "https://cdn.codearctraducciones.com/a?access=new";
    let src = source(
        &view,
        vec![
            (ACCESS, 200, GRANTED),
            (PAGES, 200, BATCH),
            (fresh, 200, "one"),
            (fresh, 200, "two"),
        ],
    );
    let expired = "https://cdn.codearctraducciones.com/a?reader_slug=book&reader_chapter=2&reader_page=1&access=eyJleHAiOjF9.sig";
    assert_eq!(src.image(expired).await?.body, b"one");
    assert_eq!(src.image(expired).await?.body, b"two");
    view.verify()
}

#[tokio::test]
async fn resolves_reader_redirect_and_series_fields() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let src = source(
        &view,
        vec![
            (
                "/book?_rsc",
                200,
                r#"1:E{"digest":"NEXT_REDIRECT;replace;https://mangas.codearctraducciones.com/1;307;"}"#,
            ),
            (
                "/1?_rsc",
                200,
                r#"2:["$",{"mangaSlugValue":"1","titulo":"A","artistaData":[],"tagsData":[],"sipnosis":"$b","portadaUrl":"r2://data/one two","estadoKey":"EN_EMISION","chapters":[]}]
b:T5,hello"#,
            ),
        ],
    );
    let ResolvedResource::Manga { manga, .. } = src
        .resolve(&format!("{BASE}/reader/book/2/cascade"))
        .await?;
    assert_eq!(manga.url, "/book");
    assert!(manga.initialized);
    assert_eq!(manga.description.as_deref(), Some("hello"));
    assert_eq!(
        manga.thumbnail_url.as_deref(),
        Some("https://data.codearctraducciones.com/one%20two")
    );
    assert!(!src.is_resolvable(&format!("{BASE}/other/book")).await?);
    assert!(!src.is_resolvable("https://other.test/book").await?);
    view.verify()
}

#[test]
fn genre_order_related_paths_and_pagination() -> Result<(), SourceError> {
    let changes = [2, 0].map(|position| FilterChange {
        position: 3,
        group_change: Some(Box::new(FilterChange {
            position,
            check_box_state: Some(true),
            ..FilterChange::default()
        })),
        ..FilterChange::default()
    });
    assert_eq!(
        filters::search(3, "a b", &changes)?,
        (
            format!("{BASE}/list?page=3&q=a%20b&generos=accion%2Cage-gap"),
            false
        )
    );
    let related = parse::related(
        r#"1:{"items":[{"href":"https://example.org/other?q=x","titulo":"Other","portada":"image"}]}"#,
    )?;
    assert_eq!(
        related.first().expect("expected test fixture entry").url,
        "/other"
    );
    let response = Response {
        code: 200,
        url: BASE.into(),
        headers: vec![],
        body: br#"<a aria-label="Pagina siguiente"></a>"#.to_vec(),
    };
    assert!(parse::list(&response, Some(4))?.has_next_page);
    assert!(!parse::list(&response, Some(5))?.has_next_page);
    Ok(())
}

#[tokio::test]
async fn appends_next_batch_in_order() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let items: Vec<_> = (1..=100)
        .map(|i| json!({"orden":i,"imagen_url":i.to_string()}))
        .collect();
    let first = json!({"items":items,"total":101}).to_string();
    let next = "/api/mangas/reader-pages?slug=book&capitulo=2&offset=0&limit=100&offset=100";
    let src = source(
        &view,
        vec![
            (ACCESS, 200, GRANTED),
            (PAGES, 200, &first),
            (
                next,
                200,
                r#"{"items":[{"orden":101,"imagen_url":"last"}],"total":101}"#,
            ),
        ],
    );
    let pages = src.page_list(&chapter()).await?;
    assert_eq!(pages.len(), 101);
    assert_eq!(
        pages
            .get(99)
            .expect("expected test fixture entry")
            .image_url
            .as_deref(),
        Some("100")
    );
    assert_eq!(
        pages
            .get(100)
            .expect("expected test fixture entry")
            .image_url
            .as_deref(),
        Some("last")
    );
    view.verify()
}
