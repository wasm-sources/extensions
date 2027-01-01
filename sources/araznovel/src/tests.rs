use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use ext_common::api::{Http, STATUS_ON_HIATUS};
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;

const LINK: &str = "https://manga.araznovel.com/series/book/one/";
const GATE: &str = "<div class='cf-turnstile'></div>";

struct MockHttp(Mutex<VecDeque<(String, String)>>);

#[async_trait]
impl Http for MockHttp {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (url, body) = self.0.lock().unwrap().pop_front().unwrap();
        assert_eq!(request.url, url);
        assert_eq!(request.method, "GET");
        let dest = if url == LINK { "document" } else { "empty" };
        assert!(
            request
                .headers
                .contains(&("Sec-Fetch-Dest".into(), dest.into()))
        );
        assert!(
            request
                .headers
                .contains(&("Referer".into(), format!("{BASE}/")))
        );
        Ok(Response {
            code: 200,
            url,
            headers: vec![],
            body: body.into_bytes(),
        })
    }
}

fn source(responses: Vec<(String, String)>, view: &TapeWebView) -> ArazNovel {
    ArazNovel::new(
        Net::Host(Arc::new(MockHttp(Mutex::new(responses.into())))),
        Arc::new(view.clone()),
    )
}

fn chapter() -> SChapter {
    SChapter {
        memo: [
            ("series".into(), "book".into()),
            ("slug".into(), "one".into()),
        ]
        .into_iter()
        .collect(),
        ..SChapter::default()
    }
}

fn reader(outcome: &Value) -> TapeWebView {
    let tape:WebViewTape=serde_json::from_value(json!({"sessions":[{
        "options":{"timeoutMs":60000},
        "steps":[
            {"call":{"method":"goto","url":LINK,"headers":[],"waitUntil":"DOM_CONTENT_LOADED"},"outcome":{"Ok":null}},
            {"call":{"method":"waitForJs","expression":READER,"timeoutMs":60000},"outcome":outcome},
            {"call":{"method":"close"},"outcome":{"Ok":null}}
        ]
    }]})).unwrap();
    TapeWebView::new(tape)
}

fn image(url: &str) -> String {
    let proxy = Url::parse_with_params("https://proxy.example/read", [("u", STANDARD.encode(url))])
        .unwrap();
    format!(
        "<img class='ao-reader-images__img' data-src='{}'>",
        STANDARD.encode(proxy.as_str())
    )
}

#[tokio::test]
async fn gated_and_direct_readers_decode_in_order() -> Result<(), SourceError> {
    let urls = [
        "https://images.example/1.jpg?a=1&b=2",
        "https://images.example/2.png",
    ];
    let html = format!(
        "<div class='ao-reader-images'>{}<img data-src='skip'>{}</div>",
        image(urls[0]),
        image(urls[1])
    );
    for body in [GATE, "<div class='g-recaptcha'></div>", &html] {
        let view = if body == html {
            TapeWebView::new(WebViewTape::default())
        } else {
            reader(&json!({"Ok":json!(html).to_string()}))
        };
        let pages = source(vec![(LINK.into(), body.into())], &view)
            .page_list(&chapter())
            .await?;
        view.verify()?;
        assert_eq!(pages.len(), 2);
        for (index, page) in pages.iter().enumerate() {
            assert_eq!(usize::try_from(page.index).unwrap(), index);
            assert_eq!(
                page.image_url.as_deref(),
                Some(*urls.get(index).expect("expected test fixture entry"))
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn gate_closes_on_timeout_and_reader_errors() -> Result<(), SourceError> {
    for (outcome, expected) in [
        (
            json!({"Err":"WebView timed out during JavaScript condition"}),
            "İnsan doğrulaması geçilemedi, bölümü WebView'de açın",
        ),
        (json!({"Err":"tab lost"}), "tab lost"),
        (json!({"Ok":"not JSON"}), "expected"),
    ] {
        let view = reader(&outcome);
        let error = source(vec![(LINK.into(), GATE.into())], &view)
            .page_list(&chapter())
            .await
            .unwrap_err();
        view.verify()?;
        assert!(error.to_string().starts_with(expected), "{error}");
    }
    Ok(())
}

#[test]
fn malformed_images_fail_instead_of_losing_pages() {
    for data in [
        "!".into(),
        STANDARD.encode("bad url"),
        STANDARD.encode("https://proxy.example/?x=1"),
        STANDARD.encode("https://proxy.example/?u=!"),
    ] {
        let html = format!("<img class='ao-reader-images__img' data-src='{data}'>");
        assert!(parse::pages(&Html::parse_document(&html)).is_err());
    }
    assert_eq!(
        parse::pages(&Html::parse_document("<img class='ao-reader-images__img'>")).unwrap(),
        []
    );
}

#[tokio::test]
async fn deep_links_decode_once_and_use_first_match() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let lookup = format!("{BASE}/wp-json/wp/v2/manga?slug=a%2Bb%20c&_fields=id");
    let details = json!({"id":42,"slug":"book","title":"A &amp; B","status":"on-hold"});
    let source = source(
        vec![
            (lookup.clone(), r#"[{"id":42},{"id":43}]"#.into()),
            (format!("{API}/42"), details.to_string()),
            (lookup, "[]".into()),
        ],
        &view,
    );
    let link = format!("{BASE}//series/a+b%20c/one/");
    assert!(source.is_resolvable(&link).await?);
    for invalid in [
        "https://other.example/series/book",
        "https://manga.araznovel.com/series/",
        "ftp://manga.araznovel.com/series/book",
    ] {
        assert!(!source.is_resolvable(invalid).await?);
    }
    let ResolvedResource::Manga { manga, chapter } = source.resolve(&link).await?;
    assert_eq!(manga.title.as_deref(), Some("A & B"));
    assert_eq!(manga.status, STATUS_ON_HIATUS);
    assert!(chapter.is_none());
    assert_eq!(source.search(1, &link, &[]).await?.mangas, []);
    view.verify()
}

#[test]
fn entities_dates_and_thumbnail_suffixes() -> Result<(), SourceError> {
    let details: parse::Details = serde_json::from_value(
        json!({"id":5,"slug":"book","title":"<i>&#8217;\r\n","chapters":[
            {"id":8,"name":"A &amp; B","slug":"one","date":"invalid"},
            {"id":9,"name":"next","slug":"two","date":"1970-01-01 00:00:01"}
        ]}),
    )
    .map_err(|error| SourceError::Other(error.to_string()))?;
    let update = details.update();
    assert_eq!(update.manga.title.as_deref(), Some("<i>’\r\n"));
    assert_eq!(
        update
            .chapters
            .first()
            .expect("expected test fixture entry")
            .name,
        "A & B"
    );
    assert_eq!(
        update
            .chapters
            .first()
            .expect("expected test fixture entry")
            .date_upload,
        0
    );
    assert_eq!(
        update
            .chapters
            .get(1)
            .expect("expected test fixture entry")
            .date_upload,
        1000
    );
    let list: parse::Listing = serde_json::from_value(json!({"has_more":false,"items":[
        {"id":5,"url":"/series/book///","title":"A","thumbnail":"a-1x2.webp"},
        {"id":6,"url":"/series/b","title":"B","thumbnail":"b-1x2.webp?v=1"}
    ]}))
    .map_err(|error| SourceError::Other(error.to_string()))?;
    let mangas = list.page()?.mangas;
    assert_eq!(
        *mangas
            .first()
            .expect("expected test fixture entry")
            .memo
            .get("slug")
            .expect("expected test fixture entry"),
        "book"
    );
    assert_eq!(
        mangas
            .first()
            .expect("expected test fixture entry")
            .thumbnail_url
            .as_deref(),
        Some("a.webp")
    );
    assert_eq!(
        mangas
            .get(1)
            .expect("expected test fixture entry")
            .thumbnail_url
            .as_deref(),
        Some("b-1x2.webp?v=1")
    );
    Ok(())
}
