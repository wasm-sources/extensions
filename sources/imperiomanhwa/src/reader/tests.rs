use super::{
    Engine, Opened, Result, URL_SAFE, URL_SAFE_NO_PAD, Value, decode, json, offsite, script, url,
};
use crate::{ImperioManhwa, sites};
use async_trait::async_trait;
use ext_common::api::{Http, SChapter, Source, SourceError};
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, Request, Response};
use std::sync::Arc;

const BASE: &str = "https://coffeemanga.net";
const CHAPTER: &str = "https://coffeemanga.net/manga/book/1/";
const MODULE: &str = "https://coffeemanga.net/build/assets/app.js";
const HTML: &str = r#"<script type="module" src="/build/assets/app.js"></script>
<script data-page="app">{"component":"Reader","props":{"chapter":{"id":7},"series":{"slug":"book"},"reader":{"seed":3},"dims":[{}],"pages":[{"n":1,"src":"https://coffeemanga.net/1","srcset":""}]}}</script>"#;
const OPENED: &str = r#"{"ep":"api/read","p":["s","t","q"],"v":0,"k":"ab","q":"a b"}"#;
const CHALLENGE: &str = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a="read";if(a!==null)o.action=a;const c="data";if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;

struct Mock;
#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response> {
        if request.url != CHAPTER {
            assert!(
                request
                    .headers
                    .iter()
                    .any(|(key, value)| key == "Referer" && value == CHAPTER)
            );
        }
        let (code, data) = match request.url.as_str() {
            CHAPTER => (200, HTML.to_owned()),
            "https://coffeemanga.net/api/read/7?s=book&q=a%20b" => (
                428,
                json!({"sitekey":"site-key","action":"read","cdata":"data"}).to_string(),
            ),
            "https://coffeemanga.net/api/read/7?s=book&q=a%20b&t=tok%2B1" => {
                let rows = json!([null,{},{"n":2,"src":null,"srcset":"https://coffeemanga.net/small 10w, https://cdn.coffeemanga.net/2 900w"}]);
                (200, json!({"c":7,"d":rows.to_string()}).to_string())
            }
            _ => return Err(SourceError::Other(request.url)),
        };
        Ok(Response {
            code,
            url: request.url,
            headers: vec![],
            body: data.into_bytes(),
        })
    }
}

fn view(reader: &Value, challenge: Option<Value>) -> TapeWebView {
    let js = script(&url(MODULE).unwrap(), &json!({"seed":3}), 7);
    let mut sessions = vec![json!({"options":{"blockImages":true},"steps":[
        {"call":{"method":"addInterceptRule","rule":offsite("coffeemanga.net")},"outcome":{"Ok":null}},
        {"call":{"method":"loadHtml","baseUrl":BASE,"html":""},"outcome":{"Ok":null}},
        {"call":{"method":"evalJs","script":js},"outcome":reader},
        {"call":{"method":"close"},"outcome":{"Ok":null}}
    ]})];
    if let Some(result) = challenge {
        sessions.push(json!({"options":{"timeoutMs":120_000},"steps":[
            {"call":{"method":"loadHtml","baseUrl":CHAPTER,"html":CHALLENGE},"outcome":{"Ok":null}},
            {"call":{"method":"waitForJs","expression":"window.__turnstileResult || null","timeoutMs":120_000},"outcome":{"Ok":result.to_string()}},
            {"call":{"method":"close"},"outcome":{"Ok":null}}
        ]}));
    }
    let tape: WebViewTape = serde_json::from_value(json!({"sessions":sessions})).unwrap();
    TapeWebView::new(tape)
}

async fn run(view: TapeWebView) -> Result<Vec<super::Page>> {
    let source = ImperioManhwa::new(
        sites::site("coffeemangaunoriginal").unwrap(),
        Net::Host(Arc::new(Mock)),
        Arc::new(view.clone()),
        Arc::new(|| 0),
    );
    let pages = source
        .page_list(&SChapter {
            url: "/manga/book/1/".into(),
            ..SChapter::default()
        })
        .await;
    view.verify().unwrap();
    pages
}

#[tokio::test]
async fn reader_and_challenge_close_before_returning_pages() {
    let pages = run(view(&json!({"Ok":OPENED}), Some(json!({"ok":"tok+1"}))))
        .await
        .unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(
        pages.first().unwrap().image_url.as_deref(),
        Some("https://coffeemanga.net/1")
    );
    assert_eq!(
        pages.get(1).unwrap().image_url.as_deref(),
        Some("https://cdn.coffeemanga.net/2")
    );
}

#[tokio::test]
async fn reader_and_challenge_close_on_errors() {
    let err = run(view(&json!({"Err":"evaluation failed"}), None))
        .await
        .unwrap_err();
    assert_eq!(err, SourceError::Other("evaluation failed".into()));
    let err = run(view(&json!({"Ok":OPENED}), Some(json!({"err":"expired"}))))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        SourceError::Other("Captcha Failed! (code: expired)".into())
    );
}

#[test]
fn all_manifest_variants_check_chapter_and_decode() {
    let mut opened: Opened = serde_json::from_str(OPENED).unwrap();
    let rows = r#"[{"n":2,"src":"image","srcset":""}]"#;
    for v in 0..9 {
        opened.v = v;
        let data = match v % 3 {
            0 => rows.into(),
            1 => URL_SAFE.encode(rows),
            _ => URL_SAFE_NO_PAD.encode(rows.bytes().map(|b| b ^ 0xab).collect::<Vec<_>>()),
        };
        let body = match v / 3 {
            1 => json!([7, null, data]),
            2 => json!({"r":{"c":7,"d":data}}),
            _ => json!({"c":7,"d":data}),
        };
        assert!(decode(&opened, 8, body.clone()).is_err());
        assert_eq!(
            decode(&opened, 7, body)
                .unwrap()
                .get(&2)
                .unwrap()
                .src
                .as_deref(),
            Some("image")
        );
    }
}
