use std::sync::Arc;

use crate::api::{
    CapturedRequest, Cookie, InterceptRule, OpenOptions, SourceError, WaitUntil, WebView,
    WebViewSession,
};

pub async fn with_session<T, F: Future<Output = Result<T, SourceError>>>(
    webview: &dyn WebView,
    options: OpenOptions,
    operation: impl FnOnce(Arc<dyn WebViewSession>) -> F,
) -> Result<T, SourceError> {
    let session: Arc<dyn WebViewSession> = webview.open(options).await?.into();
    let result = operation(Arc::clone(&session)).await;
    let closed = session.close().await;
    result.and_then(|value| closed.map(|()| value))
}

pub async fn render_html(
    webview: &dyn WebView,
    url: &str,
    headers: &[(String, String)],
    wait_until: WaitUntil,
    selector: Option<&str>,
    options: OpenOptions,
) -> Result<String, SourceError> {
    let timeout = options.timeout_ms;
    with_session(webview, options, |session| async move {
        session.goto(url, headers, wait_until).await?;
        if let Some(selector) = selector {
            session.wait_for_selector(selector, timeout).await?;
        }
        session.html().await
    })
    .await
}

pub async fn eval_on_page(
    webview: &dyn WebView,
    url: &str,
    headers: &[(String, String)],
    wait_until: WaitUntil,
    script: &str,
    options: OpenOptions,
) -> Result<String, SourceError> {
    with_session(webview, options, |session| async move {
        session.goto(url, headers, wait_until).await?;
        session.eval_js(script).await
    })
    .await
}

pub async fn capture_request(
    webview: &dyn WebView,
    url: &str,
    headers: &[(String, String)],
    rule: InterceptRule,
    wait_substring: Option<&str>,
    wait_regex: Option<&str>,
    options: OpenOptions,
) -> Result<CapturedRequest, SourceError> {
    let timeout = options.timeout_ms;
    with_session(webview, options, |session| async move {
        session.add_intercept_rule(rule).await?;
        session
            .goto(url, headers, WaitUntil::DomContentLoaded)
            .await?;
        session
            .wait_for_request(wait_substring, wait_regex, timeout)
            .await
    })
    .await
}

pub async fn local_storage_item(
    webview: &dyn WebView,
    base_url: &str,
    key: &str,
    timeout_ms: u32,
) -> Result<Option<String>, SourceError> {
    let options = OpenOptions::default().timeout_ms(timeout_ms);
    let script = format!("localStorage.getItem({})", serde_json::Value::from(key));
    with_session(webview, options, |session| async move {
        session
            .load_html(base_url, r#"<link rel="icon" href="data:,">"#)
            .await?;
        let result = session.eval_js(&script).await?;
        serde_json::from_str(&result).map_err(|error| SourceError::Other(error.to_string()))
    })
    .await
}

pub async fn cookies_for_url(
    webview: &dyn WebView,
    url: &str,
    headers: &[(String, String)],
    wait_until: WaitUntil,
    options: OpenOptions,
) -> Result<Vec<Cookie>, SourceError> {
    with_session(webview, options, |session| async move {
        session.goto(url, headers, wait_until).await?;
        session.cookies(Some(url)).await
    })
    .await
}

const DEFAULT_TURNSTILE_TIMEOUT_MS: u32 = 120_000;
const TURNSTILE_POLL: &str = "window.__turnstileResult || null";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnstileOptions {
    pub action: Option<String>,
    pub c_data: Option<String>,
    pub user_agent: Option<String>,
    pub timeout_ms: u32,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum TurnstileOutcome {
    Ok(String),
    Err(String),
}

pub async fn turnstile_token(
    webview: &dyn WebView,
    url: &str,
    site_key: &str,
    options: TurnstileOptions,
) -> Result<String, SourceError> {
    let timeout = if options.timeout_ms == 0 {
        DEFAULT_TURNSTILE_TIMEOUT_MS
    } else {
        options.timeout_ms
    };
    let mut open = OpenOptions::default().timeout_ms(timeout);
    if let Some(ua) = options.user_agent {
        open = open.user_agent(ua);
    }
    let html = turnstile_html(
        site_key,
        options.action.as_deref(),
        options.c_data.as_deref(),
    )?;
    let raw = with_session(webview, open, |session| async move {
        session.load_html(url, &html).await?;
        session.wait_for_js(TURNSTILE_POLL, timeout).await
    })
    .await?;
    let outcome: TurnstileOutcome = serde_json::from_str(&raw)
        .map_err(|error| SourceError::Other(format!("Invalid Turnstile result: {error}")))?;
    match outcome {
        TurnstileOutcome::Ok(token) => Ok(token),
        TurnstileOutcome::Err(code) => Err(SourceError::Other(format!(
            "Captcha Failed! (code: {code})"
        ))),
    }
}

fn turnstile_html(
    site_key: &str,
    action: Option<&str>,
    c_data: Option<&str>,
) -> Result<String, SourceError> {
    let key =
        serde_json::to_string(site_key).map_err(|error| SourceError::Other(error.to_string()))?;
    let action =
        serde_json::to_string(&action).map_err(|error| SourceError::Other(error.to_string()))?;
    let c_data =
        serde_json::to_string(&c_data).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(format!(
        r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){{const o={{sitekey:{key},appearance:"interaction-only",callback:t=>{{window.__turnstileResult={{ok:t}};}},"error-callback":e=>{{window.__turnstileResult={{err:String(e||"unknown")}};}},"expired-callback":()=>{{window.__turnstileResult={{err:"expired"}};}},"timeout-callback":()=>{{window.__turnstileResult={{err:"timeout"}};}}}};const a={action};if(a!==null)o.action=a;const c={c_data};if(c!==null)o.cData=c;turnstile.render("#challenge",o);}}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={{err:'script_load_failed'}}"></script></body></html>"##
    ))
}
