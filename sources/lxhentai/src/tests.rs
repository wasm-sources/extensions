use super::*;
use crate::{BASE, parse};
use ext_common::{
    Net,
    api::{Http, Source},
    webview_tape::{TapeWebView, WebViewTape},
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
const URL: &str = "https://lxmanga.top/truyen/book/1";
const HTML: &str = r#"<script>var recaptcha = 'site-key';var csrf_token='csrf';window.__lxMfkey="k";window.__lxTsAction="read";window.__lxTsNonce="nonce"</script>
<div wire:initial-data="{&quot;fingerprint&quot;:{&quot;name&quot;:&quot;chapter-viewer-images&quot;},&quot;serverMemo&quot;:{&quot;data&quot;:{&quot;manifestKid&quot;:&quot;key-id&quot;}}}"></div>"#;
const CHALLENGE: &str = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a="read";if(a!==null)o.action=a;const c="nonce";if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
fn tape(raw: &str) -> serde_json::Result<TapeWebView> {
    let tape: WebViewTape = serde_json::from_value(
        json!({"sessions":[{"options":{"timeoutMs":120_000},"steps":[
{"call":{"method":"loadHtml","baseUrl":URL,"html":CHALLENGE},"outcome":{"Ok":null}},
{"call":{"method":"waitForJs","expression":"window.__turnstileResult || null","timeoutMs":120_000},"outcome":{"Ok":raw}},
{"call":{"method":"close"},"outcome":{"Ok":null}}]}]}),
    )?;
    Ok(TapeWebView::new(tape))
}

struct Mock {
    responses: Mutex<VecDeque<String>>,
    requests: Mutex<Vec<Request>>,
}

impl Mock {
    fn new(responses: Vec<String>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::default(),
        })
    }
}

#[async_trait::async_trait]
impl Http for Mock {
    async fn send(&self, req: Request) -> Result<Response, SourceError> {
        let url = req.url.clone();
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(req);
        let body = self
            .responses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .ok_or(SourceError::NotFound)?
            .into_bytes();
        Ok(Response {
            url,
            code: 200,
            headers: vec![],
            body,
        })
    }
}

fn encode(data: &Value) -> String {
    STANDARD.encode(
        data.to_string()
            .bytes()
            .map(|b| b ^ b'k')
            .collect::<Vec<_>>(),
    )
}

fn dispatch(manifest: &Value) -> String {
    json!({"effects":{"dispatches":[{"event":"lx:srcs","data":{"data":encode(manifest)}}]}})
        .to_string()
}

fn body(req: &Request) -> serde_json::Result<Value> {
    serde_json::from_slice(req.body.as_deref().unwrap_or_default())
}

#[tokio::test]
async fn turnstile_unlocks_paginated_manifest_and_forwards_token() -> Result<(), SourceError> {
    let view = tape(r#"{"ok":"solved"}"#).unwrap();
    let http = Mock::new(vec![
        HTML.into(),
        json!({"is_bot":true}).to_string(),
        json!({"is_bot":false,"e":encode(&json!({"at":"action"}))}).to_string(),
        dispatch(
            &json!({"u":["https://cdn.example/a","decoy","extra"],"k":2,"f":[0,1],"n":"next"}),
        ),
        dispatch(&json!({"u":["https://cdn.example/b"],"m":1})),
        "image".into(),
    ]);
    let s = LXManga::new(Net::Host(Arc::<Mock>::clone(&http)), Arc::new(view.clone()));
    let pages = s.pages("/truyen/book/1").await?;
    assert_eq!(pages.len(), 2);
    assert_eq!(
        pages
            .get(1)
            .expect("expected test fixture entry")
            .image_url
            .as_deref(),
        Some("https://cdn.example/b")
    );
    assert_eq!(
        s.fetch_image(pages.first().expect("expected test fixture entry"), None)
            .await?
            .body,
        b"image"
    );
    let requests = http.requests.lock().unwrap();
    assert_eq!(
        requests.get(1).expect("expected test fixture entry").url,
        format!("{BASE}/get_token?kid=key-id")
    );
    assert_eq!(
        body(requests.get(2).expect("expected test fixture entry")).unwrap(),
        json!({"cf-turnstile-response":"solved"})
    );
    assert_eq!(
        *body(requests.get(4).expect("expected test fixture entry"))
            .unwrap()
            .pointer("/updates/0/payload/params")
            .expect("action params"),
        json!(["action", "next", "v2"])
    );
    for (k, v) in [
        ("Token", "action"),
        ("Origin", BASE),
        ("Sec-Fetch-Dest", "image"),
    ] {
        assert!(
            requests
                .get(5)
                .expect("expected test fixture entry")
                .headers
                .contains(&(k.into(), v.into()))
        );
    }
    drop(requests);
    view.verify()
}

#[tokio::test]
async fn challenge_error_closes_session() {
    let view = tape(r#"{"err":"timeout"}"#).unwrap();
    let s = LXManga::new(
        Net::Host(Mock::new(vec!["{}".into()])),
        Arc::new(view.clone()),
    );
    let err = s
        .action(URL, "csrf", "site-key", &viewer(HTML).unwrap(), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("timeout"));
    view.verify().unwrap();
}

#[test]
fn nested_viewer_and_genres() {
    use std::fmt::Write;
    let mut hex = "01".repeat(32);
    for b in HTML.bytes() {
        write!(hex, "{:02x}", b ^ 1).unwrap();
    }
    let script = format!(r#"var _x = ["{}","{}"]"#, &hex[..128], &hex[128..]);
    let v = viewer(&script).unwrap();
    assert_eq!(v.key, "k");
    assert_eq!(v.options.c_data.as_deref(), Some("nonce"));
    assert!(viewer(r#"var _x = ["invalid"]"#).is_none());
    assert_eq!(parse::genres(r#"<label @click="toggleGenre('one')">One</label><label @click="toggleGenre('one')">Other</label>"#).unwrap(),[("One".into(),"one".into())]);
}

#[tokio::test]
async fn direct_token_needs_no_session() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let s = LXManga::new(
        Net::Host(Mock::new(vec![
            r#"{"is_bot":false,"action_token":"direct"}"#.into(),
        ])),
        Arc::new(view.clone()),
    );
    assert_eq!(
        s.action(URL, "csrf", "site-key", &viewer(HTML).unwrap(), None)
            .await?,
        "direct"
    );
    view.verify()
}

#[tokio::test]
async fn genre_reset_custom_domain_and_group_changes() -> Result<(), SourceError> {
    use ext_common::api::{Filter, FilterChange, PrefValue};
    let http=Mock::new(vec![r#"<label @click="toggleGenre('one')">One</label><label @click="toggleGenre('two')">Two</label>"#.into(),String::new()]);
    let view = TapeWebView::new(WebViewTape::default());
    let s = LXManga::new(Net::Host(Arc::<Mock>::clone(&http)), Arc::new(view.clone()));
    s.set_preference(0, PrefValue::Text("https://mirror.example/".into()))
        .await?;
    assert!(
        s.is_resolvable("https://mirror.example/truyen/example/1")
            .await?
    );
    assert!(!s.is_resolvable(URL).await?);
    assert_eq!(s.filters().await?.len(), 5);
    assert!(
        matches!(s.filters().await?.last(),Some(Filter::Group{filters,..}) if filters.len()==2)
    );
    let filters: Vec<FilterChange> = serde_json::from_value(json!([
    {"position":0,"selectState":1},
    {"position":1,"selectState":4},
    {"position":2,"groupChange":{"position":1,"checkBoxState":false}},
    {"position":5,"groupChange":{"position":0,"triState":"INCLUDE"}},
    {"position":5,"groupChange":{"position":1,"triState":"EXCLUDE"}}
    ]))
    .unwrap();
    s.search(2, "a b", &filters).await?;
    assert_eq!(
        http.requests
            .lock()
            .unwrap()
            .get(1)
            .expect("expected test fixture entry")
            .url,
        concat!(
            "https://mirror.example/tim-kiem?sort=name&page=2&filter%5Bartist%5D=a%20b",
            "&filter%5Bstatus%5D=ongoing%2Cpaused&filter%5Baccept_genres%5D=one&filter%5Breject_genres%5D=two"
        )
    );
    view.verify()
}
