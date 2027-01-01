use crate::{BASE, HUB, HentaiCube};
use async_trait::async_trait;
use ext_common::api::{Http, Page, SChapter, Source, SourceError};
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, Request, Response};
use serde_json::json;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const CHAPTER: &str = "https://2tencb.pro/read/book/chap-1/";
const PAGES: &str = "https://2tencb.pro/api/pages";
const VERIFY: &str = "https://2tencb.pro/api/verify";
const READER: &str = r#"<div class="msr-reader" data-msr-api="/api/" data-msr-manga="17" data-msr-chapter="32" data-msr-key="site-key"></div>"#;
const ITEMS: &str = "\u{feff}{\"items\":[\"https://cdn.test/a.jpg?expires=2\",\"https://cdn.test/b.jpg?expires=2\"]}";
const OLD: &str = "https://cdn.test/a.jpg?expires=1";
const NEW: &str = "https://cdn.test/a.jpg?expires=2";

type Step = (&'static str, u16, &'static str);
struct Mock(Mutex<VecDeque<Step>>);

#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (url, code, data) = self.0.lock().unwrap().pop_front().unwrap();
        assert_eq!(request.url, url);
        let header = |key: &str| {
            request
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.as_str())
        };
        if matches!(url, PAGES | VERIFY) {
            assert_eq!(request.method, "POST");
            assert_eq!(header("X-MSR-Request"), Some("1"));
            assert_eq!(header("Accept"), Some("application/json"));
            assert_eq!(header("Referer"), Some(CHAPTER));
            let expected = if url == PAGES {
                r#"{"manga":17,"chapter":32}"#
            } else {
                r#"{"token":"tok-123"}"#
            };
            assert_eq!(request.body.as_deref(), Some(expected.as_bytes()));
        } else {
            assert_eq!(request.method, "GET");
            if url.starts_with("https://cdn.test/") {
                assert_eq!(header("Referer"), Some(CHAPTER));
            }
        }
        let headers = if url == HUB && code == 301 {
            vec![("Location".into(), data.to_owned())]
        } else {
            vec![]
        };
        Ok(Response {
            code,
            url: url.into(),
            headers,
            body: data.as_bytes().to_vec(),
        })
    }
}

struct Fixture {
    source: HentaiCube,
    http: Arc<Mock>,
    view: Arc<TapeWebView>,
}

impl Fixture {
    fn new(steps: &[Step], tape: WebViewTape) -> Self {
        let mut queue = VecDeque::from(steps.to_vec());
        queue.push_front((HUB, 301, BASE));
        let http = Arc::new(Mock(Mutex::new(queue)));
        let view = Arc::new(TapeWebView::new(tape));
        let source = HentaiCube::new(
            Net::Host(Arc::<Mock>::clone(&http)),
            Arc::<TapeWebView>::clone(&view),
            || 1_700_000_000_000,
        );
        Self { source, http, view }
    }

    fn verify(&self) {
        self.view.verify().unwrap();
        assert!(self.http.0.lock().unwrap().is_empty());
    }
}

fn chapter() -> SChapter {
    let mut c = SChapter {
        url: "chap-1".into(),
        ..Default::default()
    };
    c.memo.insert("mangaPath".into(), json!("/read/book/"));
    c
}

fn page(url: &str) -> Page {
    Page {
        index: 0,
        url: CHAPTER.into(),
        image_url: Some(url.into()),
        music_key: None,
    }
}

fn challenge(result: &str) -> WebViewTape {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a="msr_read";if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    serde_json::from_value(json!({"sessions":[{
        "options":{"timeoutMs":120_000},
        "steps":[
            {"call":{"method":"loadHtml","baseUrl":CHAPTER,"html":expected_html},"outcome":{"Ok":null}},
            {"call":{"method":"waitForJs","expression":"window.__turnstileResult || null","timeoutMs":120_000},"outcome":{"Ok":result}},
            {"call":{"method":"close"},"outcome":{"Ok":null}}
        ]
    }]})).unwrap()
}

#[tokio::test]
async fn direct_pages_strip_bom_and_keep_referer() {
    let f = Fixture::new(
        &[(CHAPTER, 200, READER), (PAGES, 200, ITEMS)],
        WebViewTape::default(),
    );
    let pages = f.source.page_list(&chapter()).await.unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(*pages.first().unwrap(), page(NEW));
    assert_eq!(pages.get(1).unwrap().index, 1);
    f.verify();
}

#[tokio::test]
async fn unauthorized_verifies_and_retries_once() {
    let f = Fixture::new(
        &[
            (CHAPTER, 200, READER),
            (PAGES, 401, ""),
            (VERIFY, 200, ""),
            (PAGES, 200, ITEMS),
        ],
        challenge(r#"{"ok":"tok-123"}"#),
    );
    assert_eq!(
        *f.source
            .page_list(&chapter())
            .await
            .unwrap()
            .first()
            .unwrap(),
        page(NEW)
    );
    f.verify();
}

#[tokio::test]
async fn failed_challenge_closes_session_without_retry() {
    let f = Fixture::new(
        &[(CHAPTER, 200, READER), (PAGES, 401, "")],
        challenge(r#"{"err":"expired"}"#),
    );
    let err = f.source.page_list(&chapter()).await.unwrap_err();
    assert!(matches!(err,SourceError::Other(s) if s.contains("expired")));
    f.verify();
}

#[tokio::test]
async fn failed_verification_stops_before_retry() {
    let f = Fixture::new(
        &[(CHAPTER, 200, READER), (PAGES, 401, ""), (VERIFY, 403, "")],
        challenge(r#"{"ok":"tok-123"}"#),
    );
    assert!(matches!(
        f.source.page_list(&chapter()).await,
        Err(SourceError::Http { code: 403 })
    ));
    f.verify();
}

#[tokio::test]
async fn malformed_reader_or_json_and_http_errors_do_not_open_webview() {
    for steps in [
        vec![(CHAPTER, 200, "")],
        vec![(CHAPTER, 200, READER), (PAGES, 500, "")],
        vec![(CHAPTER, 200, READER), (PAGES, 200, "{}")],
    ] {
        let f = Fixture::new(&steps, WebViewTape::default());
        assert!(f.source.page_list(&chapter()).await.is_err());
        f.verify();
    }
}

#[tokio::test]
async fn expired_links_refresh_once_for_the_chapter() {
    let f = Fixture::new(
        &[
            (OLD, 410, ""),
            (CHAPTER, 200, READER),
            (PAGES, 200, ITEMS),
            (NEW, 200, "a"),
            ("https://cdn.test/b.jpg?expires=2", 200, "b"),
        ],
        WebViewTape::default(),
    );
    for (url, data) in [(OLD, "a"), ("https://cdn.test/b.jpg?expires=1", "b")] {
        assert_eq!(
            f.source.fetch_image(&page(url), None).await.unwrap().body,
            data.as_bytes()
        );
    }
    f.verify();
}

#[tokio::test]
async fn missing_path_reports_stale_chapter() {
    let f = Fixture::new(
        &[
            (OLD, 410, ""),
            (CHAPTER, 200, READER),
            (PAGES, 200, r#"{"items":[]}"#),
        ],
        WebViewTape::default(),
    );
    assert!(
        matches!(f.source.fetch_image(&page(OLD),None).await,Err(SourceError::Other(s)) if s.contains("bộ nhớ đệm"))
    );
    f.verify();
}

#[tokio::test]
async fn hub_accepts_only_same_site_redirects_and_honors_override() {
    for (code, location, expected) in [
        (301, "https://2tencb.net/", "https://2tencb.net"),
        (301, "https://2tencb.example.net/", BASE),
        (200, "", BASE),
    ] {
        let f = Fixture::new(&[], WebViewTape::default());
        *f.http.0.lock().unwrap().front_mut().unwrap() = (HUB, code, location);
        assert_eq!(f.source.base().await, expected);
        f.source
            .set_preference(
                0,
                ext_common::api::PrefValue::Text("https://mirror.test/".into()),
            )
            .await
            .unwrap();
        assert_eq!(f.source.base().await, "https://mirror.test");
        f.verify();
    }
}

#[tokio::test]
async fn reset_exposes_genres_loaded_from_directory() {
    let f = Fixture::new(
        &[(
            "https://2tencb.pro/the-loai-genres/",
            200,
            r#"<div class="layout-list"><a class="title" href="/the-loai/sci-fi/" title="Sci Fi">Other</a></div>"#,
        )],
        WebViewTape::default(),
    );
    assert_eq!(f.source.filters().await.unwrap().len(), 8);
    let filters = f.source.filters().await.unwrap();
    assert!(
        matches!(filters.get(9).unwrap(),ext_common::api::Filter::Group{filters,..} if matches!(filters.first().unwrap(),ext_common::api::Filter::CheckBox{name,..} if name=="Sci Fi"))
    );
    assert_eq!(
        f.source.genres.get().unwrap().first().unwrap().slug,
        "sci-fi"
    );
    f.verify();
}

#[tokio::test]
async fn chapter_deep_link_follows_post_id_and_parses_second_layout() {
    let f = Fixture::new(
        &[
            (
                CHAPTER,
                200,
                r#"<body class="reading-manga"><div id="manga-reading-nav-head" data-id="17"></div></body>"#,
            ),
            (
                "https://2tencb.pro/?post_type=wp-manga&p=17",
                200,
                r#"
        <div class="post-title"><h1>Book</h1></div>
        <div id="manga-chapters-holder" data-id="17"></div>
        <div class="author-content"><a rel="tag">Writer</a><a>ignored</a></div>
        <div class="artist-content"><a>Team</a></div>
        <div class="post-content_item"><h5>Tình trạng</h5><div class="summary-content">Tạm ngưng</div></div>
        <div class="post-content_item"><h5>Tên khác</h5><div class="summary-content">Other</div></div>
        <div class="post-content_item"><h5>Loại</h5><div class="summary-content">A, B, a</div></div>
        <span id="averagerate">4</span><span id="countrate">0</span>
        <div class="manga-rate-view-comment"><span class="item"><i class="ion-ios-eye"></i>2.5K</span></div>
        "#,
            ),
        ],
        WebViewTape::default(),
    );
    let result = f.source.search(1, CHAPTER, &[]).await.unwrap();
    let m = result.mangas.first().unwrap();
    assert_eq!(m.url, "17");
    assert_eq!(m.author.as_deref(), Some("Writer"));
    assert_eq!(m.artist, None);
    assert_eq!(m.extra_info.first().unwrap().value, "Team");
    assert_eq!(m.status, ext_common::api::STATUS_ON_HIATUS);
    assert_eq!(m.alt_titles, ["Other"]);
    assert_eq!(m.genres, ["A", "B"]);
    assert_eq!(m.rating, None);
    assert_eq!(m.stats.views, Some(2500));
    f.verify();
}
