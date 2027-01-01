use crate::{BASE, WebtoonLib, reader};
use async_trait::async_trait;
use ext_common::{
    Net, Request, Response,
    api::{Fetched, Http, Page, PrefValue, SChapter, SManga, Source, SourceError},
    webview_tape::{TapeWebView, WebViewTape},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

type Step = (&'static str, u16, &'static str);
struct Mock(Mutex<VecDeque<Step>>);

#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (url, code, body) = self.0.lock().unwrap().pop_front().unwrap();
        assert_eq!(request.url, url);
        if let Some(payload) = request.body {
            assert_eq!(request.method, "POST");
            assert_eq!(payload, br#"{"token":"pass"}"#);
        } else {
            assert_eq!(request.method, "GET");
        }
        Ok(Response {
            url: url.into(),
            code,
            body: body.as_bytes().to_vec(),
            headers: vec![("Content-Type".into(), "image/png".into())],
        })
    }
}
struct Fixture {
    source: WebtoonLib,
    mock: Arc<Mock>,
    view: Arc<TapeWebView>,
}
impl Fixture {
    fn new(steps: &[Step], tape: WebViewTape) -> Self {
        let mock = Arc::new(Mock(Mutex::new(steps.to_vec().into())));
        let view = Arc::new(TapeWebView::new(tape));
        let source = WebtoonLib::new(
            Net::Host(Arc::<Mock>::clone(&mock)),
            Arc::<TapeWebView>::clone(&view),
        );
        Self { source, mock, view }
    }
    fn verify(&self) {
        self.view.verify().unwrap();
        assert!(self.mock.0.lock().unwrap().is_empty());
    }
}
fn challenge(action: &str) -> WebViewTape {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a="ACTION";if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    serde_json::from_value(json!({"sessions":[{
        "options":{"timeoutMs":120_000},
        "steps":[
            {"call":{"method":"loadHtml","baseUrl":BASE,"html":expected_html.replace("ACTION",action)},"outcome":{"Ok":null}},
            {"call":{"method":"waitForJs","expression":"window.__turnstileResult || null","timeoutMs":120_000},"outcome":{"Ok":r#"{"ok":"pass"}"#}},
            {"call":{"method":"close"},"outcome":{"Ok":null}}
        ]
    }]})).unwrap()
}

const SEARCH: &str =
    "https://api.webtoonlib.to/webtoons?page=1&pageSize=40&sort=popularityAll&q=Cat";
const READER: &str = "https://api.webtoonlib.to/chapters/by-slug/book/1?languageCode=en";
const ACCESS: &str = "https://api.webtoonlib.to/reader-content/access";
const MANIFEST: &str = "https://cdn.test/manifest";
const CLEAN: &str = "https://cdn.test/clean";
const BUBBLES: &str = r#"[{"text":"A+B & 50%","x":1,"y":2,"width":30,"height":5}]"#;

#[tokio::test]
async fn search_challenge_then_catalogue() {
    let f = Fixture::new(
        &[
            (SEARCH, 403, ""),
            (
                "https://api.webtoonlib.to/search/access",
                200,
                r#"{"challengeRequired":true,"siteKey":"site-key"}"#,
            ),
            ("https://api.webtoonlib.to/search/access/verify", 204, ""),
            (SEARCH, 429, ""),
            (
                "https://api.webtoonlib.to/webtoons?sort=popularityAll&page=1&pageSize=100",
                200,
                r#"{"items":[{"id":"1","slug":"dog","title":"Dog"}],"total":101}"#,
            ),
            (
                "https://api.webtoonlib.to/webtoons?sort=popularityAll&page=2&pageSize=100",
                200,
                r#"{"items":[{"id":"2","slug":"cat","title":"My CAT"}],"total":101}"#,
            ),
        ],
        challenge("reader-search"),
    );
    let result = f.source.search(1, " Cat ", &[]).await.unwrap();
    assert_eq!(result.mangas.len(), 1);
    assert_eq!(result.mangas.first().unwrap().url, "cat");
    assert!(!result.has_next_page);
    f.verify();
}

#[tokio::test]
async fn later_page_limited() {
    let f = Fixture::new(
        &[(
            "https://api.webtoonlib.to/webtoons?page=2&pageSize=40&sort=popularityAll&q=Cat",
            503,
            "",
        )],
        WebViewTape::default(),
    );
    let result = f.source.search(2, "Cat", &[]).await.unwrap();
    assert!(result.mangas.is_empty() && !result.has_next_page);
    f.verify();
}

fn chapter() -> SChapter {
    SChapter {
        url: "book/1".into(),
        ..Default::default()
    }
}
const SOFT: &str =
    r#"{"chapterType":"SOFTSUB","pages":[],"manifestUrl":"https://cdn.test/manifest"}"#;
#[tokio::test]
async fn reader_challenge_then_softsub() {
    let f = Fixture::new(
        &[
            (
                READER,
                200,
                r#"{"chapterType":"SOFTSUB","pages":[],"readerAccessRequired":true}"#,
            ),
            (
                ACCESS,
                200,
                r#"{"enabled":true,"verified":false,"siteKey":"site-key"}"#,
            ),
            (ACCESS, 204, ""),
            (READER, 200, SOFT),
            (
                MANIFEST,
                200,
                r#"{"sourceLanguage":"ko","pages":[{"originalImageUrl":"raw","cleanImageUrl":"https://cdn.test/clean","bubbles":[{"text":"Hi"}]},{"originalImageUrl":"original","cleanImageUrl":"unused","bubbles":[]}]}"#,
            ),
        ],
        challenge("reader-content"),
    );
    let pages = f.source.page_list(&chapter()).await.unwrap();
    let (url, fragment) = pages
        .first()
        .unwrap()
        .image_url
        .as_deref()
        .unwrap()
        .split_once('#')
        .unwrap();
    assert_eq!(url, CLEAN);
    assert_eq!(crate::decode(fragment), r#"[{"text":"Hi"}]"#);
    assert_eq!(pages.get(1).unwrap().image_url.as_deref(), Some("original"));
    f.verify();
}

#[tokio::test]
async fn english_uses_original_without_webview() {
    let f = Fixture::new(
        &[
            (READER, 200, SOFT),
            (
                MANIFEST,
                200,
                r#"{"sourceLanguage":"en","pages":[{"originalImageUrl":"https://cdn.test/raw","cleanImageUrl":"unused","bubbles":[{"text":"Hi"}]}]}"#,
            ),
            ("https://cdn.test/raw", 200, "original"),
        ],
        WebViewTape::default(),
    );
    let pages = f.source.page_list(&chapter()).await.unwrap();
    let image = f
        .source
        .fetch_image(pages.first().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(image.body, b"original");
    f.verify();
}

fn canvas(outcome: &Value) -> Fixture {
    let image = Fetched {
        content_type: "image/png".into(),
        body: b"image".to_vec(),
    };
    let bubbles: Vec<Value> = serde_json::from_str(BUBBLES).unwrap();
    let script = reader::script(&image, &bubbles);
    assert!(script.contains("data:image/png;base64,aW1hZ2U="));
    assert!(script.contains("A+B & 50%"));
    assert!(script.contains("canvas.toDataURL(\"image/jpeg\", 0.9)"));
    let tape = serde_json::from_value(json!({"sessions":[{
        "options":{"timeoutMs":30000},
        "steps":[
            {"call":{"method":"loadHtml","baseUrl":BASE,"html":reader::HTML},"outcome":{"Ok":null}},
            {"call":{"method":"evalJs","script":script},"outcome":outcome},
            {"call":{"method":"close"},"outcome":{"Ok":null}}
        ]
    }]}))
    .unwrap();
    Fixture::new(&[(CLEAN, 200, "image")], tape)
}
fn bubble_page() -> Page {
    Page {
        index: 0,
        url: String::new(),
        image_url: Some(format!("{CLEAN}#{}", crate::segment(BUBBLES))),
        music_key: None,
    }
}

#[tokio::test]
async fn canvas_decodes_and_closes() {
    let f = canvas(&json!({"Ok":r#""data:image/jpeg;base64,/9j/2Q==""#}));
    let image = f.source.fetch_image(&bubble_page(), None).await.unwrap();
    assert_eq!(image.content_type, "image/jpeg");
    assert_eq!(image.body, [255, 216, 255, 217]);
    f.verify();
}

#[tokio::test]
async fn canvas_closes_on_error() {
    let f = canvas(&json!({"Err":"decode failed"}));
    assert_eq!(
        f.source
            .fetch_image(&bubble_page(), None)
            .await
            .unwrap_err(),
        SourceError::Other("decode failed".into())
    );
    f.verify();
}

#[tokio::test]
async fn preference_applies_to_browse_and_related() {
    let f = Fixture::new(
        &[
            (
                "https://api.webtoonlib.to/webtoons?page=1&pageSize=40&sort=latestChapter&excludeAdult=true",
                200,
                r#"{"items":[],"total":0}"#,
            ),
            (
                "https://api.webtoonlib.to/webtoons/slug/book/related?limit=12",
                200,
                r#"[{"id":"1","slug":"a","title":"A","isAdult":true},{"id":"2","slug":"b","title":"B"}]"#,
            ),
        ],
        WebViewTape::default(),
    );
    f.source
        .set_preference(0, PrefValue::Bool(true))
        .await
        .unwrap();
    f.source.latest(1).await.unwrap();
    let mangas = f
        .source
        .related_mangas(&SManga {
            url: "book".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(mangas.len(), 1);
    assert_eq!(mangas.first().unwrap().url, "b");
    f.verify();
}

#[tokio::test]
async fn reset_loads_filters_and_search_uses_selected_values() {
    use ext_common::api::{Filter, FilterChange};
    let html = r#"<section aria-labelledby="browse-genres"><a href="?genre=slice%20of%20life">Slice of Life</a></section>"#;
    let tape=serde_json::from_value(json!({"sessions":[{
        "options":{"timeoutMs":30000},
        "steps":[
            {"call":{"method":"loadHtml","baseUrl":BASE,"html":r#"<link rel="icon" href="data:,">"#},"outcome":{"Ok":null}},
            {"call":{"method":"evalJs","script":crate::browse::filter_script(html.into())},"outcome":{"Ok":r#"[[],[],[["Slice of Life","slice of life"]]]"#}},
            {"call":{"method":"close"},"outcome":{"Ok":null}}
        ]
    }]})).unwrap();
    let f = Fixture::new(
        &[
            ("https://webtoonlib.to/series", 200, html),
            (
                "https://api.webtoonlib.to/webtoons?page=1&pageSize=40&sort=popularityAll&contentType=SOFTSUB&genre=slice%20of%20life",
                200,
                r#"{"items":[],"total":0}"#,
            ),
        ],
        tape,
    );
    f.source
        .set_preference(0, PrefValue::Bool(true))
        .await
        .unwrap();
    assert!(matches!(
        f.source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    assert_eq!(
        *f.source.filters().await.unwrap().get(2).unwrap(),
        Filter::Select {
            name: "Category".into(),
            values: vec!["All".into(), "Slice of Life".into()],
            default: 0
        }
    );
    let changes = [
        FilterChange {
            position: 1,
            select_state: Some(2),
            ..Default::default()
        },
        FilterChange {
            position: 2,
            select_state: Some(1),
            ..Default::default()
        },
        FilterChange {
            position: 3,
            check_box_state: Some(false),
            ..Default::default()
        },
    ];
    f.source.search(1, "", &changes).await.unwrap();
    f.verify();
}

#[tokio::test]
async fn resolved_series_and_paginated_chapters() {
    let series = (
        "https://api.webtoonlib.to/webtoons/slug/book",
        200,
        r#"{"id":"42","slug":"book","title":"Book","publisherGroup":{"name":"Group"}}"#,
    );
    let f = Fixture::new(
        &[
            series,
            series,
            (
                "https://api.webtoonlib.to/chapters/webtoons/42/chapters/paginated?sort=numberDesc&page=1&pageSize=100&languageCode=en",
                200,
                r#"{"totalPages":2,"items":[{"chapterKey":"two","label":"2.5","chapterNo":8,"episodeTitleEn":"Extra","translation":{"isOfficial":false}}]}"#,
            ),
            (
                "https://api.webtoonlib.to/chapters/webtoons/42/chapters/paginated?sort=numberDesc&page=2&pageSize=100&languageCode=en",
                200,
                r#"{"totalPages":2,"items":[{"chapterKey":"one","label":"1","chapterNo":7,"publisherLabel":"Prologue"}]}"#,
            ),
        ],
        WebViewTape::default(),
    );
    let mut listing = f
        .source
        .search(1, "https://webtoonlib.to/series/book/chapter-two", &[])
        .await
        .unwrap();
    let manga = listing.mangas.pop().unwrap();
    assert!(manga.initialized);
    let update = f
        .source
        .manga_update(manga, vec![], false, true)
        .await
        .unwrap();
    assert_eq!(update.chapters.len(), 2);
    assert_eq!(update.chapters.first().unwrap().name, "Chapter 2.5: Extra");
    assert_eq!(
        update.chapters.first().unwrap().chapter_number.to_bits(),
        2.5_f32.to_bits()
    );
    assert_eq!(
        update.chapters.first().unwrap().scanlator.as_deref(),
        Some("WebtoonLib AI")
    );
    assert_eq!(
        update.chapters.get(1).unwrap().scanlator.as_deref(),
        Some("Group")
    );
    assert_eq!(update.chapters.get(1).unwrap().url, "book/one");
    f.verify();
}
