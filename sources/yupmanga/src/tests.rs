use super::*;
use ext_common::api::Http;
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;

const HTML: &str = "<!DOCTYPE html><style>#test{color:red}</style><div id=test></div>";
const JS: &str = "return 'A+B'";
fn view(outcome: &Value) -> TapeWebView {
    let script = r#"(async () => String(await new Function("return 'A+B'")()))().catch(() => '')"#;
    let tape: WebViewTape = serde_json::from_value(json!({
        "sessions": [{
            "options": {"blockImages": true},
            "steps": [
                {"call": {"method": "loadHtml", "baseUrl": series("book"),
                    "html": reader::isolated_html(HTML)}, "outcome": {"Ok": null}},
                {"call": {"method": "evalJs", "script": script}, "outcome": outcome},
                {"call": {"method": "close"}, "outcome": {"Ok": null}}
            ]
        }]
    }))
    .unwrap();
    TapeWebView::new(tape)
}

struct Mock(StdMutex<VecDeque<(&'static str, &'static str)>>);
#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (path, body) = self.0.lock().unwrap().pop_front().unwrap();
        assert_eq!(request.url, format!("{BASE}{path}"));
        let mut url = request.url;
        if path.starts_with("/ajax/") {
            assert_eq!(request.method, "POST");
            assert!(
                request
                    .headers
                    .contains(&("X-Requested-With".into(), "XMLHttpRequest".into()))
            );
            let form = String::from_utf8(request.body.unwrap()).unwrap();
            if path.contains("complete_ad") {
                assert!(form.contains("chapter_entrance"));
                assert!(form.contains("name=\"nonce\"\r\n\r\nabc"));
            } else {
                assert!(
                    request
                        .headers
                        .contains(&("Referer".into(), series("book")))
                );
                let suffix = if path.contains("open_chapter") {
                    "&challenge_id=c&answer=A%2BB"
                } else {
                    ""
                };
                assert_eq!(form, format!("chapter_key=1.00&s=book{suffix}"));
            }
        } else if body.contains("adTicket") {
            url = format!("{BASE}/box-modal.php?ticket=1");
        }
        Ok(Response {
            url,
            code: 200,
            body: body.as_bytes().to_vec(),
            headers: vec![],
        })
    }
}

fn source(view: &TapeWebView, requests: Vec<(&'static str, &'static str)>) -> Yupmanga {
    Yupmanga::new(
        Net::Host(Arc::new(Mock(StdMutex::new(requests.into())))),
        Arc::new(view.clone()),
    )
}

#[tokio::test]
async fn challenge_interstitial_and_reader() -> Result<(), SourceError> {
    let view = view(&json!({"Ok":r#""A+B""#}));
    let reader = "/reader_v2.php?chapter=42&token=t%2B%2F&page=1";
    let source = source(
        &view,
        vec![
            ("/series.php?id=book", HTML),
            (
                "/ajax/get_challenge.php",
                r#"{"success":true,"challenge_id":"c","challenge_js":"return 'A+B'"}"#,
            ),
            (
                "/ajax/open_chapter.php",
                r#"{"success":true,"chapter_id":"42","token":"t+/"}"#,
            ),
            (
                reader,
                r#"<script>let countdown = 0; adTicket = {"chapter":"42","nonce":"abc"}</script>"#,
            ),
            ("/ajax/complete_ad_interstitial.php", ""),
            (reader, "<script>const config={totalPages: 2}</script>"),
        ],
    );
    let pages = source
        .page_list(&SChapter {
            url: "1.00#book".into(),
            ..SChapter::default()
        })
        .await?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages.get(1).expect("expected test fixture entry").index, 1);
    assert_eq!(
        source
            .image_url(pages.get(1).expect("expected test fixture entry"))
            .await?,
        format!("{BASE}/image-proxy-v2.php?chapter=42&page=2&token=t%2B%2F&context=reader")
    );
    view.verify()
}

#[tokio::test]
async fn challenge_failure_closes_session() -> Result<(), SourceError> {
    for (result, message) in [
        (json!({"Err":"timeout"}), "timeout"),
        (json!({"Ok":"\"\""}), "Error solving challenge"),
    ] {
        let view = view(&result);
        let error = source(&view, vec![])
            .solve(&series("book"), HTML, JS)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), message);
        view.verify()?;
    }
    Ok(())
}

#[tokio::test]
async fn links_and_outdated_keys() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let source = source(
        &view,
        vec![(
            "/series.php?id=book",
            "<main><div class=container><h1>Book</h1></div></main>",
        )],
    );
    assert!(source.is_resolvable(&series("book")).await?);
    assert!(
        !source
            .is_resolvable("https://example.com/series.php?id=book")
            .await?
    );
    let ResolvedResource::Manga { manga, .. } = source.resolve(&series("book")).await?;
    assert_eq!(manga.title.as_deref(), Some("Book"));
    assert_eq!(chapter_url("/ajax/read.php?s=book"), series("book"));
    assert!(source.search(1, "xy", &[]).await.is_err());
    for key in ["1.", "1e2", "2#", "1.2.3#book", "/ajax/read.php?s=book"] {
        assert!(
            source
                .reader(key)
                .await
                .unwrap_err()
                .to_string()
                .starts_with("Información desactualizada")
        );
    }
    view.verify()
}

#[test]
fn chapter_parser_keeps_stable_numbers() -> Result<(), SourceError> {
    let chapters = parse::chapters(
        r#"<div class="comic-card"><a data-chapter="rotating" data-chapter-key="01.50"></a><h3>A &amp; B</h3></div>
<div class="comic-card"><a data-chapter-key="1e2"></a><h3>bad</h3></div>
<div class="comic-card"><a data-chapter-key="3"></a></div>"#,
        "book",
    )?;
    assert_eq!(chapters.len(), 1);
    assert_eq!(
        chapters.first().expect("expected test fixture entry").url,
        "01.50#book"
    );
    assert_eq!(
        chapters.first().expect("expected test fixture entry").name,
        "A & B"
    );
    Ok(())
}
