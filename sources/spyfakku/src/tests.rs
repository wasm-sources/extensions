use super::*;
use ext_common::{
    Request, Response,
    api::{Http, OpenOptions, SortSelection, WaitUntil},
    webview_tape::{TapeWebView, WebViewCall, WebViewSessionTranscript, WebViewStep, WebViewTape},
};
use serde_json::{Value, json};
use std::sync::Mutex as Log;

const URL: &str = "https://fakkuonion.airdns.org:4096/api/library";
const CHALLENGE: &str = r#"<script id="anubis_challenge"></script>"#;

#[derive(Default)]
struct MockHttp(Log<Vec<Request>>);

#[async_trait]
impl Http for MockHttp {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let mut log = self.0.lock().unwrap();
        let url = request.url.clone();
        log.push(request);
        let (code, body) = if log.len() == 1 {
            (403, CHALLENGE)
        } else {
            (200, "resolved")
        };
        drop(log);
        Ok(Response {
            url,
            code,
            headers: vec![],
            body: body.as_bytes().to_vec(),
        })
    }
}

fn cookie(value: &str) -> Value {
    json!([{"name":"techaro.lol-anubis-auth","value":value,"domain":"fakkuonion.airdns.org","path":"/","secure":true,"httpOnly":true}])
}

fn transcript(results: Vec<Result<Value, String>>) -> WebViewTape {
    let mut steps = vec![WebViewStep {
        call: WebViewCall::Goto {
            url: URL.into(),
            headers: vec![],
            wait_until: WaitUntil::Load,
        },
        outcome: Ok(Value::Null),
    }];
    steps.extend(results.into_iter().map(|outcome| WebViewStep {
        call: WebViewCall::Cookies {
            url: Some(URL.into()),
        },
        outcome,
    }));
    steps.push(WebViewStep {
        call: WebViewCall::Close,
        outcome: Ok(Value::Null),
    });
    WebViewTape {
        sessions: vec![WebViewSessionTranscript {
            options: OpenOptions::default()
                .timeout_ms(20_000)
                .user_agent("test-agent"),
            open_error: None,
            steps,
        }],
    }
}

fn setup(tape: WebViewTape) -> (SpyFakku, Arc<MockHttp>, Arc<TapeWebView>) {
    let http = Arc::new(MockHttp::default());
    let view = Arc::new(TapeWebView::new(tape));
    (
        SpyFakku::new(
            Net::Host(Arc::<MockHttp>::clone(&http)),
            Arc::<TapeWebView>::clone(&view),
        ),
        http,
        view,
    )
}

#[tokio::test]
async fn challenge_retries_once_with_nonblank_cookie() {
    let (source, http, view) = setup(transcript(vec![Ok(cookie(" ")), Ok(cookie("token="))]));
    let request = Request::get(URL).header("User-Agent", "test-agent");
    let response = source.send(request.clone()).await.unwrap();
    assert_eq!(response.text(), "resolved");
    view.verify().unwrap();
    assert_eq!(
        *http.0.lock().unwrap(),
        [
            request.clone(),
            request.header("Cookie", "techaro.lol-anubis-auth=token=")
        ]
    );
}

#[tokio::test]
async fn challenge_timeout_closes_session_without_retry() {
    let (source, http, view) = setup(transcript(vec![Err("timeout".into())]));
    let request = Request::get(URL).header("User-Agent", "test-agent");
    assert!(source.send(request).await.is_err());
    view.verify().unwrap();
    assert_eq!(http.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn other_mirror_passes_through_and_rewrites_image_host() {
    let (source, http, view) = setup(WebViewTape::default());
    source
        .set_preference(0, PrefValue::Text("1".into()))
        .await
        .unwrap();
    let result = source
        .fetch_thumbnail("http://127.0.0.1/image/abc/1?type=cover")
        .await;
    assert_eq!(result.unwrap_err(), SourceError::Http { code: 403 });
    view.verify().unwrap();
    let requests = http.0.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests.first().unwrap().url,
        "https://fakku.cc/image/abc/1?type=cover"
    );
}

#[test]
fn random_sort_generates_alphanumeric_seed() {
    let sort = FilterChange {
        sort_state: Some(SortSelection {
            index: 5,
            ascending: true,
        }),
        ..FilterChange::default()
    };
    let mut seeds = std::collections::HashSet::new();
    for _ in 0..20 {
        let params = filters::search(2, "", std::slice::from_ref(&sort));
        let seed = params
            .strip_prefix("sort=random&seed=")
            .unwrap()
            .strip_suffix("&order=asc&limit=24&q=&page=2")
            .unwrap();
        assert!((4..=8).contains(&seed.len()) && seed.bytes().all(|b| b.is_ascii_alphanumeric()));
        seeds.insert(seed.to_owned());
    }
    assert!(seeds.len() > 1);
}

#[test]
fn terms_follow_filter_order_and_preserve_exclusions() {
    let changes = [
        FilterChange {
            position: 6,
            text_state: Some("Artist Name".into()),
            ..FilterChange::default()
        },
        FilterChange {
            position: 5,
            text_state: Some("one, , -two words".into()),
            ..FilterChange::default()
        },
        FilterChange {
            position: 1,
            select_state: Some(4),
            ..FilterChange::default()
        },
    ];
    assert_eq!(
        filters::search(3, " q ", &changes),
        "sort=released_at&order=desc&limit=48&q=q%20tag%3Aone%20-tag%3Atwo_words%20artist%3AArtist_Name&page=3"
    );
}

struct LegacyArchive;

#[async_trait]
impl Http for LegacyArchive {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (code,body)=match request.url.as_str(){
            "https://hentalk.pw/api/g/42"=>(404,Vec::new()),
            "https://hentalk.pw/g/42/__data.json"=>(200,json!({"nodes":[{"data":[null,{
                "hash":2,"title":3,"thumbnail":4,"description":5,"releasedAt":6,"createdAt":7,"size":8,"pages":9,"tags":10,"unknown":-1
            },"abc","Title",1,null,"2026-09-11T00:00:00Z","2026-09-26 04:11:23",1234,2,[11,15,19],
            null,null,"circle","Studio",null,null,"artist","Artist",null,null,"magazine","Magazine"
            ]}]}).to_string().into_bytes()),
            _=>return Err(SourceError::NotFound),
        };
        Ok(Response {
            code,
            body,
            url: request.url,
            headers: vec![],
        })
    }
}

#[tokio::test]
async fn legacy_link_falls_back_to_indexed_data_and_full_title() {
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let source = SpyFakku::new(
        Net::Host(Arc::new(LegacyArchive)),
        Arc::<TapeWebView>::clone(&view),
    );
    source
        .set_preference(1, PrefValue::Bool(true))
        .await
        .unwrap();
    let ResolvedResource::Manga { manga, .. } = source
        .resolve("https://fakku.cc/archive/42/old")
        .await
        .unwrap();
    assert_eq!(
        manga.title.as_deref(),
        Some("[Studio (Artist)] Title (Magazine)")
    );
    assert_eq!(manga.url, "/archive/42/old?2&hash=abc");
    assert_eq!(manga.author.as_deref(), Some("Studio"));
    view.verify().unwrap();
}
