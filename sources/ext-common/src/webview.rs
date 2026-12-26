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
    let result = operation(session.clone()).await;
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
