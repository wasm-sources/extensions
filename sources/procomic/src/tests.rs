use super::*;
use ext_common::{
    Response,
    api::{Http, OpenOptions, TriState, WaitUntil},
    webview_tape::{
        TapeWebView, WebViewCall as Call, WebViewSessionTranscript, WebViewStep, WebViewTape,
    },
};
use image::{ImageFormat, Rgb, RgbImage};
use serde_json::{Value, json};
use std::{collections::VecDeque, io::Cursor};

struct Mock {
    responses: std::sync::Mutex<VecDeque<(u16, Vec<u8>)>>,
    requests: std::sync::Mutex<Vec<Request>>,
}
#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (code, body) = self
            .responses
            .lock()
            .map_err(|_error| error("Responses poisoned"))?
            .pop_front()
            .ok_or_else(|| error("Unexpected request"))?;
        let url = request.url.clone();
        self.requests
            .lock()
            .map_err(|_error| error("Requests poisoned"))?
            .push(request);
        Ok(Response {
            code,
            url,
            body,
            headers: vec![],
        })
    }
}
fn fixture(
    steps: Vec<WebViewStep>,
    responses: Vec<(u16, Vec<u8>)>,
) -> (ProComic, Arc<TapeWebView>, Arc<Mock>) {
    let sessions = if steps.is_empty() {
        vec![]
    } else {
        vec![WebViewSessionTranscript {
            options: OpenOptions::default().timeout_ms(120_000),
            open_error: None,
            steps,
        }]
    };
    let view = Arc::new(TapeWebView::new(WebViewTape { sessions }));
    let mock = Arc::new(Mock {
        responses: std::sync::Mutex::new(responses.into()),
        requests: std::sync::Mutex::default(),
    });
    let source = ProComic::new(
        Net::Host(Arc::<Mock>::clone(&mock)),
        Arc::<TapeWebView>::clone(&view),
        || 1_798_308_152_046,
    );
    (source, view, mock)
}
fn step(call: Call, v: Value) -> WebViewStep {
    WebViewStep {
        call,
        outcome: Ok(v),
    }
}
fn close() -> WebViewStep {
    step(Call::Close, Value::Null)
}
fn chapter() -> SChapter {
    SChapter {
        url: "7".into(),
        memo: [
            ("slug".into(), json!("book")),
            ("number".into(), json!("1")),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    }
}
fn open(base: &str, landed: &str) -> [WebViewStep; 2] {
    [
        step(
            Call::Goto {
                url: format!("{base}/ar/chapter/book-1-7"),
                headers: vec![("Cookie".into(), "safe_browsing=off".into())],
                wait_until: WaitUntil::Load,
            },
            Value::Null,
        ),
        step(Call::CurrentUrl, json!(format!("{base}{landed}"))),
    ]
}
fn slot(index: usize, result: &Value) -> WebViewStep {
    step(
        Call::WaitForJs {
            expression: reader::script(index),
            timeout_ms: 120_000,
        },
        Value::String(result.to_string()),
    )
}
#[tokio::test]
async fn turnstile_retries_listing_and_caches_token() {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"0x4AAAAAACk1d7qWJi_of2qU",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a=null;if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    let steps = vec![
        step(
            Call::LoadHtml {
                base_url: format!("{BASE}/ar/series"),
                html: expected_html.into(),
            },
            Value::Null,
        ),
        step(
            Call::WaitForJs {
                expression: "window.__turnstileResult || null".into(),
                timeout_ms: 120_000,
            },
            json!(r#"{"ok":"token"}"#),
        ),
        close(),
    ];
    let listing = json!({"data":[],"meta":{"page":1,"pages":1}})
        .to_string()
        .into_bytes();
    let (s, v, m) = fixture(
        steps,
        vec![(403, vec![]), (200, listing.clone()), (200, listing)],
    );
    s.popular(1).await.unwrap();
    s.latest(1).await.unwrap();
    v.verify().unwrap();
    let requests = m.requests.lock().unwrap();
    assert_eq!(requests.first().unwrap().url, requests.get(1).unwrap().url);
    assert_eq!(requests.len(), 3);
    for (i, r) in requests.iter().enumerate() {
        assert_eq!(
            r.headers
                .contains(&("x-turnstile-token".into(), "token".into())),
            i != 0
        );
    }
}

fn selection(position: i32, state: i32) -> FilterChange {
    FilterChange {
        position,
        select_state: Some(state),
        ..Default::default()
    }
}
fn genre(position: i32, state: TriState) -> FilterChange {
    FilterChange {
        position: 4,
        group_change: Some(Box::new(FilterChange {
            position,
            tri_state: Some(state),
            ..Default::default()
        })),
        ..Default::default()
    }
}
#[tokio::test]
async fn filter_query_and_genre_matching() {
    let genres = json!([{"en":"Action","ar":"أكشن"},{"en":"Horror"}]);
    let item = |id, genres: Value| json!({"id":id,"title":"book","type":"manhwa","slug":"book","cdn_path":"cdn","metadata":{"genres":genres}});
    let response = json!({"meta":{"page":1,"pages":2},"data":[item(1,json!(["Action"])),item(2,json!(["Action","Horror"])),item(3,json!([]))]});
    let (s, v, m) = fixture(
        vec![],
        vec![
            (200, genres.to_string().into_bytes()),
            (200, response.to_string().into_bytes()),
        ],
    );
    assert_eq!(s.filters().await.unwrap().len(), 6);
    assert!(
        matches!(s.filters().await.unwrap().get(4).unwrap(),Filter::Group{filters,..} if filters.len()==2)
    );
    let changes = [
        selection(0, 3),
        selection(1, 4),
        selection(2, 2),
        selection(3, 3),
        genre(0, TriState::Include),
        genre(1, TriState::Exclude),
    ];
    let page = s.search(1, "my book", &changes).await.unwrap();
    assert_eq!(page.mangas.len(), 1);
    assert_eq!(page.mangas.first().unwrap().url, "1");
    let url = Url::parse(&m.requests.lock().unwrap().get(1).unwrap().url).unwrap();
    assert_eq!(
        url.query_pairs().collect::<Vec<_>>(),
        [
            ("search", "my book"),
            ("sort", "total_popularity"),
            ("type", "manhwa"),
            ("progress", "متوقف من الراو"),
            ("year", "2025"),
            ("limit", "50"),
            ("page", "1")
        ]
        .map(|(k, v)| (k.into(), v.into()))
    );
    v.verify().unwrap();
}

const FIRST: &str = "https://cdn.procomic.im/i/1";
const SECOND: &str = "https://cdn.procomic.im/chapters/2";
#[tokio::test]
async fn discovers_ordered_pages_and_remembers_mirror() {
    let mut steps = open(BASE, "/ar/book-3").to_vec();
    steps.extend(open(MIRROR, "/ar/chapter/book-1-7"));
    steps.extend([
        slot(0, &json!({"origin":MIRROR,"count":2,"url":FIRST})),
        slot(1, &json!({"origin":MIRROR,"count":2,"url":SECOND})),
        close(),
    ]);
    let (s, v, m) = fixture(steps, vec![(200, vec![1, 2])]);
    let pages = s.page_list(&chapter()).await.unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages.first().unwrap().image_url.as_deref(), Some(FIRST));
    assert_eq!(pages.get(1).unwrap().image_url.as_deref(), Some(SECOND));
    assert_eq!(pages.get(1).unwrap().index, 1);
    assert_eq!(s.base(), MIRROR);
    assert_eq!(
        s.fetch_image(pages.first().unwrap(), None)
            .await
            .unwrap()
            .body,
        [1, 2]
    );
    assert!(
        m.requests
            .lock()
            .unwrap()
            .first()
            .unwrap()
            .headers
            .contains(&("Referer".into(), format!("{MIRROR}/")))
    );
    v.verify().unwrap();
}

#[tokio::test]
async fn closes_reader_on_untrusted_origin_or_image() {
    for (origin, url) in [
        ("https://example.org", FIRST),
        (BASE, "https://fakeprocomic.im/i/1"),
    ] {
        let mut steps = open(BASE, "/ar/chapter/book-1-7").to_vec();
        steps.extend([
            slot(0, &json!({"origin":origin,"count":1,"url":url})),
            close(),
        ]);
        let (s, v, _) = fixture(steps, vec![]);
        assert!(s.page_list(&chapter()).await.is_err());
        v.verify().unwrap();
    }
}

fn tile(rgb: [u8; 3], format: ImageFormat) -> image::ImageResult<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_pixel(16, 16, Rgb(rgb)).write_to(&mut bytes, format)?;
    Ok(bytes.into_inner())
}

#[tokio::test]
async fn stitches_png_and_jpeg_on_white_canvas() {
    let mut steps = open(BASE, "/ar/chapter/book-1-7").to_vec();
    steps.extend([
        slot(
            0,
            &json!({"origin":BASE,"count":1,"pieces":[
            {"url":FIRST,"left":0,"top":0,"width":0.5,"height":0.5},
            {"url":SECOND,"left":0.5,"top":0.5,"width":0.5,"height":0.5}
            ]}),
        ),
        close(),
    ]);
    let (s, v, _) = fixture(
        steps,
        vec![
            (200, tile([255, 0, 0], ImageFormat::Png).unwrap()),
            (200, tile([0, 0, 255], ImageFormat::Jpeg).unwrap()),
        ],
    );
    let pages = s.page_list(&chapter()).await.unwrap();
    v.verify().unwrap();
    let result = s.fetch_image(pages.first().unwrap(), None).await.unwrap();
    assert_eq!(result.content_type, "image/jpeg");
    assert_eq!(
        image::guess_format(&result.body).unwrap(),
        ImageFormat::Jpeg
    );
    let img = image::load_from_memory(&result.body).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (32, 32));
    assert!(img.get_pixel(8, 8).0[0] > 245 && img.get_pixel(8, 8).0[2] < 10);
    assert!(img.get_pixel(24, 24).0[2] > 245 && img.get_pixel(24, 24).0[0] < 10);
    assert!(img.get_pixel(8, 24).0.iter().all(|v| *v > 245));
}

#[tokio::test]
async fn chapter_link_resolves_content_on_primary_host() {
    let (s, v, m) = fixture(
        vec![],
        vec![
            (200, br#"{"content_id":42}"#.to_vec()),
            (
                200,
                br#"{"id":42,"title":"Book","slug":"book","type":"manga","cdn_path":"cdn"}"#
                    .to_vec(),
            ),
        ],
    );
    let page = s
        .search(1, "https://procomic.net/en/chapter/book-1-7", &[])
        .await
        .unwrap();
    assert_eq!(page.mangas.first().unwrap().url, "42");
    let requests = m.requests.lock().unwrap();
    assert_eq!(
        requests.first().unwrap().url,
        format!("{BASE}/api/public/chapters/7")
    );
    assert_eq!(
        requests.get(1).unwrap().url,
        format!("{BASE}/api/public/content/42")
    );
    v.verify().unwrap();
}

#[tokio::test]
async fn backfills_type_and_respects_locked_preference() {
    let chapters=json!({"total":2,"data":[{"id":7,"chapter_number":"1","language":"AR","lockedForever":true},{"id":8,"chapter_number":"2","language":"EN"}]}).to_string().into_bytes();
    let (s, v, m) = fixture(
        vec![],
        vec![
            (
                200,
                br#"{"id":42,"title":"Book","slug":"book","type":"manga","cdn_path":"cdn"}"#
                    .to_vec(),
            ),
            (200, chapters.clone()),
            (200, chapters),
        ],
    );
    let manga = SManga {
        url: "42".into(),
        ..Default::default()
    };
    let update = s.manga_update(manga, vec![], false, true).await.unwrap();
    assert_eq!(update.chapters, Vec::<SChapter>::new());
    assert_eq!(*update.manga.memo.get("type").unwrap(), "manga");
    s.set_preference(0, PrefValue::Bool(true)).await.unwrap();
    let update = s
        .manga_update(update.manga, vec![], false, true)
        .await
        .unwrap();
    assert_eq!(update.chapters.len(), 1);
    assert_eq!(
        update.chapters.first().unwrap().content_access,
        ext_common::api::ContentAccess::Locked
    );
    assert_eq!(
        m.requests.lock().unwrap().get(1).unwrap().url,
        format!("{BASE}/api/public/manga/42/chapters?limit=100&order=desc&page=1")
    );
    v.verify().unwrap();
}

#[tokio::test]
async fn latest_skips_novels_and_continues_from_api_cursor() {
    let responses=(1..=3).map(|page|{
let kind=if page==1{"novel"}else{"manga"};
let data=json!({"meta":{"page":page,"pages":3},"data":[{"id":page,"title":"Book","slug":"book","type":kind,"cdn_path":"cdn"}]});
(200,data.to_string().into_bytes())
}).collect();
    let (s, v, m) = fixture(vec![], responses);
    let first = s.latest(1).await.unwrap();
    assert_eq!(first.mangas.first().unwrap().url, "2");
    assert!(first.has_next_page);
    let last = s.latest(2).await.unwrap();
    assert_eq!(last.mangas.first().unwrap().url, "3");
    assert!(!last.has_next_page);
    for (i, r) in m.requests.lock().unwrap().iter().enumerate() {
        assert_eq!(
            r.url,
            format!(
                "{BASE}/api/public/content?sort=latest_chapter&limit=12&page={}",
                i + 1
            )
        );
    }
    v.verify().unwrap();
}
