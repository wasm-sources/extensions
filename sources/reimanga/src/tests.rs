use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::{BASE, ReiManga};
use async_trait::async_trait;
use ext_common::api::{Http, OpenOptions, Page, SChapter, Source, SourceError};
use ext_common::webview_tape::{
    TapeWebView, WebViewCall as Call, WebViewSessionTranscript, WebViewStep, WebViewTape,
};
use ext_common::{Net, Request, Response};
use serde_json::{Value, json};

const URL: &str = "https://reimanga.net/manga/test-11/22";
const HANDOFF: &str = r#"0:{"chapter":{"chapterId":22,"mangaId":11},"readerNonce":"nonce"}"#;
const GUARD: &str = r#"{"data":{"kid":"kid","key":"a2V5","now":1700000123,"expires_in":3600,"turnstile_site_key":"site-key"}}"#;
const CHALLENGE: &str = r#"{"guard":true,"error":"challenge_required"}"#;
const TOKEN: &str = r#"{"data":{"token":"chapter-token"}}"#;
const PACK: &str = r#"{"images":[],"pack":{"index":{"p":[[30,1,2],[50,3,4],[20,5,6]],"s":[2,1]},"urls":["https://cdn.test/a","https://cdn.test/b"]}}"#;

#[derive(Default)]
struct Mock {
    replies: Mutex<VecDeque<(u16, &'static str)>>,
    requests: Mutex<Vec<Request>>,
}

#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (code, body) = self
            .replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .ok_or(SourceError::NotFound)?;
        let url = request.url.clone();
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(request);
        let content = if body.starts_with("0:") {
            "text/x-component"
        } else {
            "application/json; charset=utf-8"
        };
        Ok(Response {
            code,
            url,
            headers: vec![("Content-Type".into(), content.into())],
            body: body.as_bytes().to_vec(),
        })
    }
}

fn challenge_tape(result: Result<Value, String>) -> WebViewTape {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a=null;if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    WebViewTape {
        sessions: vec![WebViewSessionTranscript {
            options: OpenOptions::default().timeout_ms(120_000),
            open_error: None,
            steps: vec![
                WebViewStep {
                    call: Call::LoadHtml {
                        base_url: URL.into(),
                        html: expected_html.into(),
                    },
                    outcome: Ok(Value::Null),
                },
                WebViewStep {
                    call: Call::WaitForJs {
                        expression: "window.__turnstileResult || null".into(),
                        timeout_ms: 120_000,
                    },
                    outcome: result,
                },
                WebViewStep {
                    call: Call::Close,
                    outcome: Ok(Value::Null),
                },
            ],
        }],
    }
}

fn fixture(
    replies: &[(u16, &'static str)],
    tape: WebViewTape,
) -> (ReiManga, Arc<Mock>, Arc<TapeWebView>) {
    let net = Arc::new(Mock {
        replies: Mutex::new(replies.iter().copied().collect()),
        ..Mock::default()
    });
    let view = Arc::new(TapeWebView::new(tape));
    (
        ReiManga::new(
            Net::Host(Arc::<Mock>::clone(&net)),
            Arc::<TapeWebView>::clone(&view),
            || 1_700_000_000_000,
        ),
        net,
        view,
    )
}

fn header<'a>(r: &'a Request, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn body(request: &Request) -> Value {
    serde_json::from_slice(request.body.as_deref().unwrap_or_default()).unwrap_or_default()
}

fn chapter() -> SChapter {
    SChapter {
        url: "test-11/22".into(),
        ..SChapter::default()
    }
}

#[tokio::test]
async fn signs_calls_retries_challenge_and_closes_view() {
    let (source, http, view) = fixture(
        &[
            (200, HANDOFF),
            (200, GUARD),
            (403, CHALLENGE),
            (200, r#"{"data":{"pass":"verified","expires_in":600}}"#),
            (200, TOKEN),
            (200, PACK),
        ],
        challenge_tape(Ok(json!(r#"{"ok":"solved"}"#))),
    );
    let pages = source.page_list(&chapter()).await.unwrap();
    view.verify().unwrap();
    assert_eq!(
        pages
            .iter()
            .filter_map(|p| p.image_url.as_deref())
            .collect::<Vec<_>>(),
        [
            "https://cdn.test/a#0-29",
            "https://cdn.test/a#30-79",
            "https://cdn.test/b#0-19"
        ]
    );
    let calls = http.requests.lock().unwrap();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls.first().unwrap().url, URL);
    assert_eq!(header(calls.first().unwrap(), "rsc"), Some("1"));
    assert_eq!(
        calls.get(1).unwrap().url,
        format!("{BASE}/api/reader/guard")
    );
    assert_eq!(
        body(calls.get(1).unwrap()),
        json!({"nonce":"nonce","mangaId":11})
    );
    assert_eq!(
        calls.get(2).unwrap().url,
        format!("{BASE}/api/reader/chapter-token")
    );
    assert_eq!(
        body(calls.get(2).unwrap()),
        json!({"chapterId":22,"nonce":"nonce","mangaId":11})
    );
    assert_eq!(header(calls.get(2).unwrap(), "X-Reader-Pass"), None);
    assert_eq!(
        calls.get(3).unwrap().url,
        format!("{BASE}/api/reader/guard/verify")
    );
    assert_eq!(body(calls.get(3).unwrap()), json!({"token":"solved"}));
    for i in [2, 4] {
        assert_eq!(
            header(calls.get(i).unwrap(), "X-Reader-Sig"),
            Some("v1.kid.1700000123.-.k4worDat0kfvWcBa0oDshw")
        );
    }
    for r in calls.get(4..).unwrap() {
        assert_eq!(header(r, "X-Reader-Pass"), Some("verified"));
        assert_eq!(header(r, "Referer"), Some(URL));
    }
    assert_eq!(
        calls.get(5).unwrap().url,
        format!("{BASE}/api/chapters/22/images?server=1")
    );
    assert_eq!(
        header(calls.get(5).unwrap(), "X-Reader-Sig"),
        Some("v1.kid.1700000123.-.LND2hG6h5VirEjkWXYcDPw")
    );
    assert_eq!(
        header(calls.get(5).unwrap(), "X-Chapter-Token"),
        Some("chapter-token")
    );
}

#[tokio::test]
async fn closes_view_on_challenge_error() {
    let (source, http, view) = fixture(
        &[(200, HANDOFF), (200, GUARD), (403, CHALLENGE)],
        challenge_tape(Err("timeout".into())),
    );
    assert!(source.page_list(&chapter()).await.is_err());
    view.verify().unwrap();
    assert!(http.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn refreshes_guard_once_and_reuses_session() {
    let refusal = r#"{"guard":true}"#;
    let images = r#"{"images":[{"image_url":"https://cdn.test/page"}]}"#;
    let (source, http, view) = fixture(
        &[
            (200, HANDOFF),
            (200, GUARD),
            (403, refusal),
            (200, GUARD),
            (200, TOKEN),
            (200, images),
            (200, HANDOFF),
            (403, refusal),
            (200, GUARD),
            (403, refusal),
        ],
        WebViewTape::default(),
    );
    let pages = source.page_list(&chapter()).await.unwrap();
    assert_eq!(
        pages.first().unwrap().image_url.as_deref(),
        Some("https://cdn.test/page")
    );
    assert_eq!(
        source.page_list(&chapter()).await.unwrap_err(),
        SourceError::Http { code: 403 }
    );
    assert!(http.replies.lock().unwrap().is_empty());
    view.verify().unwrap();
}

#[tokio::test]
async fn requests_range_only_for_packed_pages() {
    let (source, http, view) = fixture(&[(206, "part"), (200, "whole")], WebViewTape::default());
    for url in ["https://cdn.test/a#30-79", "https://cdn.test/b"] {
        let page = Page {
            image_url: Some(url.into()),
            ..Page::default()
        };
        source.fetch_image(&page, None).await.unwrap();
    }
    let calls = http.requests.lock().unwrap();
    assert_eq!(calls.first().unwrap().url, "https://cdn.test/a");
    assert_eq!(header(calls.first().unwrap(), "Range"), Some("bytes=30-79"));
    assert_eq!(header(calls.get(1).unwrap(), "Range"), None);
    view.verify().unwrap();
}

#[tokio::test]
async fn caches_sorted_filters_and_applies_exclusions() {
    use ext_common::api::{Filter, FilterChange, PrefValue, Preference, TriState};
    let tags = r#"0:{"genres":[{"name":"Drama","slug":"drama"},{"name":"Action","slug":"action"}],"tags":[{"name":"Magic","slug":"magic"}]}"#;
    let result = r#"{"initialData":[],"pagination":{"currentPage":1,"totalPages":2}}"#;
    let (source, http, view) = fixture(&[(200, tags), (200, result)], WebViewTape::default());
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    let prefs = source
        .set_preference(0, PrefValue::Multi(vec!["magic".into()]))
        .await
        .unwrap();
    assert!(
        matches!(prefs.first().unwrap(),Preference::MultiSelectListPreference{summary:Some(s),enabled:true,..} if s=="Magic")
    );
    let filters = source.filters().await.unwrap();
    assert!(
        matches!(filters.get(3).unwrap(),Filter::Group{filters,..} if matches!(filters.first().unwrap(),Filter::TriState{default:TriState::Exclude,..}))
    );
    let changes = [FilterChange {
        position: 2,
        group_change: Some(Box::new(FilterChange {
            position: 0,
            tri_state: Some(TriState::Include),
            ..FilterChange::default()
        })),
        ..FilterChange::default()
    }];
    assert!(
        source
            .search(1, " a b ", &changes)
            .await
            .unwrap()
            .has_next_page
    );
    let calls = http.requests.lock().unwrap();
    assert_eq!(
        calls.first().unwrap().url,
        format!("{BASE}/advanced-search")
    );
    assert_eq!(
        calls.get(1).unwrap().url,
        format!(
            "{BASE}/api/manga?page=1&limit=24&search=a%20b&sort=latest&order=desc&genre=action&excludeGenres=magic"
        )
    );
    view.verify().unwrap();
}

#[tokio::test]
async fn resolves_duplicates_and_reuses_main_id() {
    use ext_common::api::ResolvedResource;
    let duplicate =
        r#"{"manga":{"name_url":"duplicate","title":"Duplicate","id":11,"main_manga_id":42}}"#;
    let main = r#"{"manga":{"name_url":"main","title":"Main","id":42,"completed":1}}"#;
    let chapters =
        r#"0:{"manga":{"name_url":"main","id":42},"chapters":[{"name":"  Chapter   1 ","id":5}]}"#;
    let (source, http, view) = fixture(
        &[(200, duplicate), (200, main), (200, main), (200, chapters)],
        WebViewTape::default(),
    );
    let ResolvedResource::Manga { mut manga, .. } = source.resolve(URL).await.unwrap();
    assert_eq!(manga.url, "main-42");
    assert_eq!(*manga.memo.get("mangaId").unwrap(), 42);
    manga.url = "duplicate-11".into();
    let update = source
        .manga_update(manga, vec![], false, true)
        .await
        .unwrap();
    assert_eq!(update.chapters.first().unwrap().url, "main-42/5");
    assert_eq!(update.chapters.first().unwrap().name, "Chapter 1");
    let calls = http.requests.lock().unwrap();
    assert_eq!(calls.get(1).unwrap().url, format!("{BASE}/api/manga/42"));
    assert_eq!(calls.get(2).unwrap().url, calls.get(1).unwrap().url);
    assert_eq!(calls.get(3).unwrap().url, format!("{BASE}/manga/main-42"));
    view.verify().unwrap();
}

#[tokio::test]
async fn fetches_related_manga_by_url_suffix() {
    let entries = r#"[{"id":3,"name_url":"another","title":"Another"}]"#;
    let (source, http, view) = fixture(&[(200, entries)], WebViewTape::default());
    let manga = ext_common::api::SManga {
        url: "test-series-11".into(),
        ..ext_common::api::SManga::default()
    };
    let related = source.related_manga(&manga).await.unwrap();
    assert_eq!(related.first().unwrap().url, "another-3");
    assert_eq!(
        http.requests.lock().unwrap().first().unwrap().url,
        format!("{BASE}/api/manga/11/similar")
    );
    view.verify().unwrap();
}
