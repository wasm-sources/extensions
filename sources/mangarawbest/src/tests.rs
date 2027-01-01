use std::collections::VecDeque;
use std::sync::Mutex;

use ext_common::api::{Http, STATUS_ONGOING};
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use serde_json::{Value, json};

use super::*;

const LIST: &str = r#"<div class="manga-vertical">
    <img data-src="/thumb.jpg"><h3><a href="https://mangaraw.best/raw/book">The &amp; Book</a></h3>
    </div><a class="paging_prevnext next"><li></li></a>"#;
const DETAILS: &str = r#"<div>
    <img class="cover" src="/cover.jpg">
    <div><h1>本</h1></div>
    <div class="items-center"><span>状態：</span><span>進行中</span></div>
    <div class="items-center"><span>別名</span><span>本, Book, Book, , Hon</span></div>
    </div>
    <div><h3>説明</h3><p>Hon Raw free</p><p>First.</p><p></p><p>Second.</p></div>
    <div id="chapterList">
    <a href="/raw/book/2"><span>第2話</span><span>2 時間前</span></a>
    <a href="book/1"><span>第1話</span><span>unknown</span></a>
    </div>"#;
const NOW: i64 = 1_700_000_000_000;

fn header<'a>(request: &'a Request, key: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

#[test]
fn document_and_image_headers_follow_fetch_kind_and_site() -> Result<(), SourceError> {
    let document = Fetch::Document.request(BASE)?;
    assert_eq!(header(&document, "Referer"), Some("https://mangaraw.best/"));
    assert_eq!(header(&document, "Sec-Fetch-Dest"), Some("document"));
    assert_eq!(header(&document, "Sec-Fetch-Mode"), Some("navigate"));
    assert_eq!(header(&document, "Sec-Fetch-Site"), Some("same-origin"));
    assert_eq!(header(&document, "Sec-Fetch-User"), Some("?1"));
    assert_eq!(header(&document, "Upgrade-Insecure-Requests"), Some("1"));
    assert_eq!(header(&document, "Priority"), Some("u=0, i"));
    assert_eq!(
        header(&document, "Accept"),
        Some(
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7"
        )
    );
    for (url, site) in [
        ("https://mangaraw.best/1.jpg", "same-origin"),
        ("https://cdn.mangaraw.best/1.jpg", "same-site"),
        ("https://notmangaraw.best/1.jpg", "cross-site"),
    ] {
        let image = Fetch::Image.request(url)?;
        assert_eq!(header(&image, "Referer"), Some("https://mangaraw.best/"));
        assert_eq!(header(&image, "Sec-Fetch-Dest"), Some("image"));
        assert_eq!(header(&image, "Sec-Fetch-Mode"), Some("no-cors"));
        assert_eq!(header(&image, "Sec-Fetch-Site"), Some(site));
        assert_eq!(header(&image, "Sec-Fetch-User"), None);
        assert_eq!(header(&image, "Upgrade-Insecure-Requests"), None);
        assert_eq!(header(&image, "Priority"), Some("i"));
        assert_eq!(
            header(&image, "Sec-Fetch-Storage-Access"),
            (site == "cross-site").then_some("active")
        );
        assert_eq!(
            header(&image, "Accept"),
            Some("image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8")
        );
    }
    let insecure = Fetch::Image.request("http://cdn.example/1.jpg")?;
    assert_eq!(header(&insecure, "Referer"), None);
    assert_eq!(header(&insecure, "Sec-Fetch-Site"), None);
    Ok(())
}

struct MockHttp(Mutex<VecDeque<(&'static str, &'static str)>>);

#[async_trait]
impl Http for MockHttp {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (path, data) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request");
        let url = if path.starts_with('/') {
            format!("{BASE}{path}")
        } else {
            path.into()
        };
        assert_eq!(request.url, url);
        assert_eq!(request.method, "GET");
        let dest = if matches!(data, "cover" | "image") {
            "image"
        } else {
            "document"
        };
        assert_eq!(header(&request, "Sec-Fetch-Dest"), Some(dest));
        let (code, mime) = if data.is_empty() {
            (404, "text/plain")
        } else if matches!(data, "cover" | "image") {
            (200, "image/jpeg")
        } else {
            (200, "text/html")
        };
        Ok(Response {
            code,
            url,
            headers: vec![("Content-Type".into(), mime.into())],
            body: data.as_bytes().to_vec(),
        })
    }
}

fn source(requests: Vec<(&'static str, &'static str)>, view: &TapeWebView) -> MangarawBest {
    MangarawBest::new(
        Net::Host(Arc::new(MockHttp(Mutex::new(requests.into())))),
        Arc::new(view.clone()),
        || NOW,
    )
}

fn reader(outcome: &Value) -> TapeWebView {
    let tape: WebViewTape = serde_json::from_value(json!({
        "sessions": [{
            "options": { "blockImages": true },
            "steps": [
                {"call": {"method": "addInterceptRule", "rule": offsite_rule()}, "outcome": {"Ok": null}},
                {"call": {"method": "goto", "url": "https://mangaraw.best/raw/book/2",
                    "headers": [], "waitUntil": "DOM_CONTENT_LOADED"}, "outcome": {"Ok": null}},
                {"call": {"method": "waitForJs", "expression": PAGES_SCRIPT, "timeoutMs": 30000}, "outcome": outcome},
                {"call": {"method": "close"}, "outcome": {"Ok": null}}
            ]
        }]
    })).unwrap();
    TapeWebView::new(tape)
}

#[tokio::test]
async fn popular_to_reader_and_image_bytes() -> Result<(), SourceError> {
    let view =
        reader(&json!({"Ok": r#"["https://cdn.example/2.jpg","https://cdn.example/1.jpg"]"#}));
    let source = source(
        vec![
            (
                "/manga-list?sort=-views&filter%5Bstatus%5D=2%2C1&page=1",
                LIST,
            ),
            ("/raw/book", DETAILS),
            ("/cover.jpg", "cover"),
            ("https://cdn.example/2.jpg", "image"),
        ],
        &view,
    );
    let listing = source.popular(1).await?;
    assert!(listing.has_next_page);
    assert_eq!(listing.mangas.len(), 1);
    let book = listing.mangas.into_iter().next().unwrap();
    assert_eq!(book.title.as_deref(), Some("The & Book"));
    assert_eq!(book.url, "/raw/book");
    assert_eq!(
        book.thumbnail_url.as_deref(),
        Some("https://mangaraw.best/thumb.jpg")
    );
    let MangaUpdate {
        manga, chapters, ..
    } = source.manga_update(book, vec![], true, true).await?;
    assert_eq!(manga.title.as_deref(), Some("本"));
    assert_eq!(manga.status, STATUS_ONGOING);
    assert_eq!(
        manga.description.as_deref(),
        Some("First.\n\nSecond.\n\n**Alternative Names:**\n- Book\n- Hon")
    );
    assert_eq!(chapters.len(), 2);
    assert_eq!(
        chapters.first().expect("expected test fixture entry").name,
        "第2話"
    );
    assert_eq!(
        chapters
            .first()
            .expect("expected test fixture entry")
            .date_upload,
        NOW - 7_200_000
    );
    assert_eq!(
        chapters
            .get(1)
            .expect("expected test fixture entry")
            .date_upload,
        0
    );
    let (url, links) = source.urls(Some(&manga), &chapters).await?;
    assert_eq!(url.as_deref(), Some("https://mangaraw.best/raw/book"));
    assert_eq!(
        links
            .get(1)
            .expect("expected test fixture entry")
            .as_deref(),
        Some("https://mangaraw.best/raw/book/1")
    );
    assert_eq!(
        source
            .fetch_thumbnail(manga.thumbnail_url.as_ref().unwrap())
            .await?
            .body,
        b"cover"
    );
    let pages = source
        .page_list(chapters.first().expect("expected test fixture entry"))
        .await?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages.first().expect("expected test fixture entry").index, 0);
    assert_eq!(pages.get(1).expect("expected test fixture entry").index, 1);
    assert_eq!(
        source
            .image_url(pages.get(1).expect("expected test fixture entry"))
            .await?,
        "https://cdn.example/1.jpg"
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let fetched = source
        .fetch_image(
            pages.first().expect("expected test fixture entry"),
            Some(tx),
        )
        .await?;
    assert_eq!(fetched.content_type, "image/jpeg");
    assert_eq!(fetched.body, b"image");
    assert_eq!(rx.try_recv(), Ok(100));
    view.verify()
}

#[tokio::test]
async fn listing_resolution_and_chapters_decode_paths_once() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let listing =
        r#"<div class="manga-vertical"><h3><a href="/raw/%E6%9C%AC%20A+B">本</a></h3></div>"#;
    let details = r#"<div><div><h1>本</h1></div></div><div id="chapterList">
        <a href="/raw/%E6%9C%AC%20A+B/%E8%A9%B1%202+%2520"><span>話</span></a></div>"#;
    let source = source(
        vec![
            (
                "/manga-list?sort=-views&filter%5Bstatus%5D=2%2C1&page=1",
                listing,
            ),
            ("/raw/%E6%9C%AC%20A+B", details),
            ("/raw/%E6%9C%AC%20A+B", details),
        ],
        &view,
    );
    let book = source.popular(1).await?.mangas.remove(0);
    assert_eq!(book.url, "/raw/本 A+B");
    let update = source.manga_update(book, vec![], true, true).await?;
    assert_eq!(
        update
            .chapters
            .first()
            .expect("expected test fixture entry")
            .url,
        "/raw/本 A+B/話 2+%20"
    );
    let ResolvedResource::Manga { manga, .. } = source
        .resolve("https://mangaraw.best/manga/%E6%9C%AC%20A+B/1")
        .await?;
    assert_eq!(manga.url, "/raw/本 A+B");
    assert_eq!(
        manga_path(&Url::parse("https://mangaraw.best/%72aw/%2520+").unwrap()).as_deref(),
        Some("/raw/%20+")
    );
    view.verify()
}

#[tokio::test]
async fn latest_search_and_filters() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let source = source(
        vec![
            (
                "/manga-list?sort=-updated_at&filter%5Bstatus%5D=2%2C1&page=2",
                LIST,
            ),
            (
                "/manga-list?sort=name&filter%5Bname%5D=A%20%26%20B&filter%5Bstatus%5D=1&page=3",
                r#"<a class="paging_prevnext next"><li class="disabled"></li></a>"#,
            ),
            (
                "/manga-list?sort=-views&filter%5Bstatus%5D=2%2C1&page=4",
                LIST,
            ),
        ],
        &view,
    );
    assert!(source.latest(2).await?.has_next_page);
    let filters = source.filters().await?;
    assert!(
        matches!(filters.first().expect("expected test fixture entry"), Filter::Select { name, values, default: 0 } if name == "並び替え" && *values.get(6).expect("expected test fixture entry") == "A-Z")
    );
    assert!(
        matches!(filters.get(1).expect("expected test fixture entry"), Filter::Select { name, values, default: 0 } if name == "状態" && *values.get(2).expect("expected test fixture entry") == "完了")
    );
    let changes = [(0, 6), (1, 2)].map(|(position, state)| FilterChange {
        position,
        select_state: Some(state),
        ..FilterChange::default()
    });
    let results = source.search(3, " A & B ", &changes).await?;
    assert!(!results.has_next_page);
    assert_eq!(results.mangas, []);
    assert_eq!(source.search(4, "  ", &[]).await?.mangas.len(), 1);
    view.verify()
}

#[tokio::test]
async fn deep_links_and_http_errors() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let source = source(
        vec![
            ("/raw/book", DETAILS),
            ("/raw/book", DETAILS),
            ("/raw/missing", ""),
        ],
        &view,
    );
    assert!(
        source
            .is_resolvable("https://mangaraw.best/raw/book")
            .await?
    );
    assert!(!source.is_resolvable("https://mangaraw.best/raw/").await?);
    assert_eq!(
        source
            .search(1, "https://other.example/raw/book", &[])
            .await?
            .mangas,
        []
    );
    let url = "https://mangaraw.best/manga/book/2?lang=ja";
    let results = source.search(1, url, &[]).await?;
    assert_eq!(
        results
            .mangas
            .first()
            .expect("expected test fixture entry")
            .url,
        "/raw/book"
    );
    let ResolvedResource::Manga { manga, chapter } = source.resolve(url).await?;
    assert_eq!(results.mangas, [manga]);
    assert!(chapter.is_none());
    assert!(matches!(
        source.resolve("https://mangaraw.best/raw/missing").await,
        Err(SourceError::Http { code: 404 })
    ));
    view.verify()
}

#[tokio::test]
async fn reader_errors_close_the_session() -> Result<(), SourceError> {
    let chapter = SChapter {
        url: "/raw/book/2".into(),
        ..SChapter::default()
    };
    for (outcome, message) in [
        (
            json!({"Ok": "\"error\""}),
            "The site could not load this chapter's pages",
        ),
        (json!({"Ok": "not an array"}), "Invalid reader page list"),
        (json!({"Err": "timeout"}), "timeout"),
    ] {
        let view = reader(&outcome);
        let error = source(vec![], &view).page_list(&chapter).await.unwrap_err();
        assert!(error.to_string().starts_with(message));
        view.verify()?;
    }
    Ok(())
}

#[test]
fn urls_and_manifest() {
    let rule = offsite_rule();
    assert_eq!(rule.action, ext_common::api::InterceptAction::Block);
    let regex = regex::Regex::new(&rule.url_regex.unwrap()).unwrap();
    assert!(!regex.is_match("https://mangaraw.best/scripts/reader.js"));
    for url in [
        "https://mangaraw.best.other.example/",
        "https://manga/",
        "http://other.example/pixel",
    ] {
        assert!(regex.is_match(url));
    }
    let manifest: Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let source = source(vec![], &TapeWebView::new(WebViewTape::default()));
    let info = source.info();
    assert_eq!(
        *manifest
            .get("sources")
            .unwrap()
            .get(0)
            .unwrap()
            .get("id")
            .unwrap(),
        info.id
    );
    assert_eq!(
        *manifest
            .get("sources")
            .unwrap()
            .get(0)
            .unwrap()
            .get("name")
            .unwrap(),
        info.name
    );
    assert_eq!(
        *manifest
            .get("sources")
            .unwrap()
            .get(0)
            .unwrap()
            .get("lang")
            .unwrap(),
        info.lang
    );
    assert_eq!(
        *manifest
            .get("sources")
            .unwrap()
            .get(0)
            .unwrap()
            .get("baseUrl")
            .unwrap(),
        info.base_url.as_deref().unwrap()
    );
    assert!(info.supports_latest);
}
