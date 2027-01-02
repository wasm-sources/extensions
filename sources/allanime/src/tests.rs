use super::*;
use ext_common::Response;
use ext_common::api::{Http, OpenOptions};
use ext_common::webview_tape::{
    TapeWebView, WebViewCall as Call, WebViewSessionTranscript, WebViewStep, WebViewTape,
};
use serde_json::json;
use std::sync::Mutex;

#[derive(Default)]
struct ReaderHttp(Mutex<Vec<Value>>);

#[async_trait]
impl Http for ReaderHttp {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, "https://api.mkissa.net/api");
        assert!(
            request
                .headers
                .contains(&("x-build-id".into(), "194".into()))
        );
        let body: Value =
            serde_json::from_slice(request.body.as_deref().unwrap_or_default()).map_err(error)?;
        let mut requests = self.0.lock().map_err(error)?;
        let reply = if requests.is_empty() {
            json!({"errors":[{"message":"NEED_CAPTCHA"}]})
        } else {
            json!({"data":{"tobeparsed":"encrypted"}})
        };
        requests.push(body);
        drop(requests);
        Ok(Response {
            url: request.url,
            code: 200,
            headers: vec![],
            body: reply.to_string().into_bytes(),
        })
    }
}

fn step(call: Call, value: impl Serialize) -> WebViewStep {
    WebViewStep {
        call,
        outcome: Ok(json!(value)),
    }
}
fn load(html: &str) -> WebViewStep {
    step(
        Call::LoadHtml {
            base_url: "https://mkissa.to/".into(),
            html: html.into(),
        },
        (),
    )
}

fn reader_session(decrypt: bool) -> WebViewSessionTranscript {
    let query = include_str!("pages.graphql");
    let input = json!({"query":query,"ts":300_000});
    let mut steps = vec![
        load(r#"<link rel="icon" href="data:,">"#),
        step(
            Call::EvalJs {
                script: include_str!("crypto.bundle").into(),
            },
            "null",
        ),
        step(
            Call::EvalJs {
                script: format!("globalThis.readerCrypto({input})"),
            },
            r#""signature""#,
        ),
    ];
    if decrypt {
        let pages = json!({"chapterPages":{"edges":[{"pictureUrls":null},{"pictureUrlHead":"https://cdn.test/book/","pictureUrls":[{"url":"01.jpg"},{"url":"/02.jpg"}]}]}});
        steps.push(step(
            Call::EvalJs {
                script: r#"globalThis.readerCrypto({"payload":"encrypted"})"#.into(),
            },
            pages.to_string(),
        ));
    }
    steps.push(step(Call::Close, ()));
    WebViewSessionTranscript {
        options: OpenOptions::default(),
        open_error: None,
        steps,
    }
}
fn challenge(result: Result<&str, &str>) -> WebViewSessionTranscript {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"0x4AAAAAADXpHZ1lTeqKwhch",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a=null;if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    WebViewSessionTranscript {
        options: OpenOptions::default().timeout_ms(120_000),
        open_error: None,
        steps: vec![
            load(expected_html),
            WebViewStep {
                call: Call::WaitForJs {
                    expression: "window.__turnstileResult || null".into(),
                    timeout_ms: 120_000,
                },
                outcome: result.map(Value::from).map_err(String::from),
            },
            step(Call::Close, ()),
        ],
    }
}

async fn run_reader(
    result: Result<&str, &str>,
    retry: bool,
) -> Result<(Result<Vec<Page>, SourceError>, Vec<Value>), SourceError> {
    let mut sessions = vec![reader_session(false), challenge(result)];
    if retry {
        sessions.push(reader_session(true));
    }
    let view = Arc::new(TapeWebView::new(WebViewTape { sessions }));
    let http = Arc::new(ReaderHttp::default());
    let source = AllManga::new(
        Net::Host(Arc::<ReaderHttp>::clone(&http)),
        Arc::<TapeWebView>::clone(&view),
        || 321_123,
    );
    let chapter = SChapter {
        url: "/read/abc/slug/chapter-12.5-sub".into(),
        ..SChapter::default()
    };
    let pages = source.page_list(&chapter).await;
    view.verify().map_err(error)?;
    Ok((pages, http.0.lock().map_err(error)?.clone()))
}

#[tokio::test]
async fn turnstile_retries_once_and_closes_every_session() {
    let (pages, requests) = run_reader(Ok(r#"{"ok":"token"}"#), true).await.unwrap();
    let pages = pages.unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(
        pages.first().unwrap().image_url.as_deref(),
        Some("https://cdn.test/book/01.jpg")
    );
    assert_eq!(
        pages.get(1).unwrap().image_url.as_deref(),
        Some("https://cdn.test/02.jpg")
    );
    assert_eq!(pages.get(1).unwrap().index, 1);
    assert_eq!(requests.len(), 2);
    assert_eq!(
        *requests.first().unwrap().get("variables").unwrap(),
        json!({"chapterString":"12.5","mangaId":"abc","translationType":"sub","limit":10,"offset":0})
    );
    assert_eq!(
        *requests.first().unwrap().get("extensions").unwrap(),
        json!({"k":"k9","aaReq":"signature"})
    );
    assert_eq!(
        *requests
            .get(1)
            .unwrap()
            .get("extensions")
            .unwrap()
            .get("captcha")
            .unwrap(),
        json!({"token":"token","provider":"turnstile1"})
    );
}

#[tokio::test]
async fn turnstile_failure_and_browser_error_close_without_retry() {
    for (outcome, expected) in [
        (
            Ok(r#"{"err":"expired"}"#),
            "Captcha Failed! (code: expired)",
        ),
        (Err("browser timeout"), "browser timeout"),
    ] {
        let (result, requests) = run_reader(outcome, false).await.unwrap();
        assert!(result.unwrap_err().to_string().contains(expected));
        assert_eq!(requests.len(), 1);
    }
}

#[test]
fn graphql_errors_and_timing() {
    assert_eq!(
        data(json!({"data":{"value":1}})).unwrap(),
        json!({"value":1})
    );
    assert!(data(json!({"data":null})).is_err());
    let err =
        data(json!({"errors":[{"message":"first"},{"message":"second"}],"data":{}})).unwrap_err();
    assert_eq!(err.to_string(), "first\nsecond");
    assert_eq!(retry_after("Try again in 12 seconds"), Some(12));
    assert_eq!(retry_after("again in 1second"), Some(1));
    assert_eq!(retry_after("NEED_CAPTCHA"), None);
}

#[test]
fn filters_exclude_include_and_omit_defaults() {
    let filters: Vec<FilterChange> = serde_json::from_value(json!([
    {"position":1,"selectState":3},
    {"position":2,"groupChange":{"position":1,"triState":"INCLUDE"}},
    {"position":2,"groupChange":{"position":2,"triState":"EXCLUDE"}}
    ]))
    .unwrap();
    assert_eq!(
        json!(options::variables(2, "", &filters, true)),
        json!({"search":{"genres":["Action"],"excludeGenres":["Adult"],"isManga":true,"allowAdult":true,"allowUnknown":false},"size":20,"page":2,"translationType":"sub","countryOrigin":"KR"})
    );
}

#[test]
fn order_titles_and_legacy_urls() {
    let update=parse::update(&json!({"manga":{"_id":"abc","name":"Title","availableChaptersDetail":{"sub":["2","1.50"]},"pageStatus":{"userScoreCount":2,"userScoreAverValue":8.6}},"episodeInfos":[{"episodeIdNum":"1.5","notes":"Part 1.5"},{"episodeIdNum":2,"notes":"Finale"}]}),"abc",Some("slug")).unwrap();
    assert_eq!(update.manga.description, None);
    assert_eq!(
        update.manga.rating.as_ref().map(|r| (r.score, r.votes)),
        Some((86, Some(2)))
    );
    assert_eq!(update.chapters.first().unwrap().name, "Chapter 2: Finale");
    assert_eq!(update.chapters.get(1).unwrap().name, "Chapter 1.5");
    assert_eq!(
        update.chapters.get(1).unwrap().url,
        "/read/abc/slug/chapter-1.5-sub"
    );
    assert_eq!(
        deep_link(&Url::parse("https://allmanga.to/read/a%20b/chapter-1").unwrap()).as_deref(),
        Some("a b")
    );
    assert_eq!(
        deep_link(&Url::parse("https://other.test/manga/abc").unwrap()),
        None
    );
    assert_eq!(
        reader::image_url("https://cdn.test/a%20b.jpg?token=abc", Some("800")).unwrap(),
        "https://wp.youtube-anime.com/cdn.test/a%20b.jpg?w=800"
    );
}

#[tokio::test]
async fn preferences_and_modern_urls() {
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let source = AllManga::new(
        Net::Tape(std::path::PathBuf::new()),
        Arc::<TapeWebView>::clone(&view),
        || 0,
    );
    source
        .set_preference(1, PrefValue::Bool(true))
        .await
        .unwrap();
    let prefs = source
        .set_preference(0, PrefValue::Text("480".into()))
        .await
        .unwrap();
    assert_eq!(
        *json!(prefs).get(0).unwrap().get("currentValue").unwrap(),
        "480"
    );
    assert_eq!(
        *json!(prefs).get(1).unwrap().get("currentValue").unwrap(),
        true
    );
    let manga = SManga {
        url: "/manga/abc".into(),
        ..SManga::default()
    };
    let mut chapter = SChapter {
        url: "12.5".into(),
        ..SChapter::default()
    };
    chapter.memo.insert("mangaId".into(), "abc".into());
    let (title, chapters) = source.urls(Some(&manga), &[chapter]).await.unwrap();
    assert_eq!(
        title.as_deref(),
        Some("https://mkissa.to/manga/abc?fromSearch=1")
    );
    assert_eq!(
        chapters.first().unwrap().as_deref(),
        Some("https://mkissa.to/manga/abc/chapter-12.5-sub")
    );
    assert_eq!(source.related(&manga).await.unwrap(), Vec::<SManga>::new());
    view.verify().unwrap();
}
