use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::api::{
    CapturedRequest, Cookie, InterceptRule, OpenOptions, SourceError, WaitUntil, WebView,
    WebViewSession, decode_error, encode_error,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebViewTape {
    pub sessions: Vec<WebViewSessionTranscript>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebViewSessionTranscript {
    pub options: OpenOptions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_error: Option<String>,
    pub steps: Vec<WebViewStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebViewStep {
    pub call: WebViewCall,
    pub outcome: Result<Value, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "method",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WebViewCall {
    AddInitScript {
        script: String,
    },
    AddInterceptRule {
        rule: InterceptRule,
    },
    Goto {
        url: String,
        headers: Vec<(String, String)>,
        wait_until: WaitUntil,
    },
    LoadHtml {
        base_url: String,
        html: String,
    },
    WaitForSelector {
        selector: String,
        timeout_ms: u32,
    },
    WaitForJs {
        expression: String,
        timeout_ms: u32,
    },
    WaitForRequest {
        url_substring: Option<String>,
        url_regex: Option<String>,
        timeout_ms: u32,
    },
    CapturedRequests,
    EvalJs {
        script: String,
    },
    Html,
    CurrentUrl,
    Cookies {
        url: Option<String>,
    },
    Close,
}

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn message(error: &SourceError) -> String {
    match error {
        SourceError::Other(text) if decode_error(text) == *error => text.clone(),
        SourceError::Http { .. }
        | SourceError::Io { .. }
        | SourceError::Unsupported
        | SourceError::NotFound
        | SourceError::Other(_) => encode_error(error),
    }
}

fn sanitize(value: &mut Value) {
    const SENSITIVE: &[&str] = &[
        "authorization",
        "cookie",
        "set-cookie",
        "proxy-authorization",
        "x-api-key",
        "x-auth-token",
    ];
    match value {
        Value::String(text) => {
            if let Some((end, _)) = text.char_indices().nth(120) {
                let length = text.chars().count();
                text.truncate(end);
                let _formatted = write!(text, "… ({length} chars)");
            }
        }
        Value::Array(items) => {
            if let [Value::String(name), value] = items.as_mut_slice()
                && SENSITIVE.iter().any(|key| name.eq_ignore_ascii_case(key))
            {
                *value = Value::from("[redacted]");
            } else {
                items.iter_mut().for_each(sanitize);
            }
        }
        Value::Object(fields) => fields.values_mut().for_each(sanitize),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn diagnostic(value: &impl Serialize) -> Value {
    let mut value = serde_json::to_value(value).unwrap_or_default();
    sanitize(&mut value);
    value
}

fn difference<T: Serialize>(expected: &T, actual: &T) -> String {
    let mut expected = serde_json::to_value(expected).unwrap_or_default();
    let mut actual = serde_json::to_value(actual).unwrap_or_default();
    if let (Some(left), Some(right)) = (expected.as_object_mut(), actual.as_object_mut()) {
        left.retain(|key, value| {
            if key != "method" && right.get(key) == Some(value) {
                right.remove(key);
                return false;
            }
            true
        });
    }
    sanitize(&mut expected);
    sanitize(&mut actual);
    format!("expected {expected}, got {actual}")
}

#[derive(Clone)]
pub struct TapeWebView(Arc<Mutex<Replay>>);

struct Replay {
    tape: WebViewTape,
    positions: Vec<usize>,
    first_mismatch: Option<String>,
}

impl Replay {
    fn mismatch(&mut self, message: String) -> SourceError {
        if self.first_mismatch.is_none() {
            self.first_mismatch = Some(message.clone());
        }
        SourceError::Other(message)
    }
}

impl TapeWebView {
    #[must_use]
    pub fn new(tape: WebViewTape) -> Self {
        Self(Arc::new(Mutex::new(Replay {
            tape,
            positions: Vec::new(),
            first_mismatch: None,
        })))
    }

    pub fn verify(&self) -> Result<(), SourceError> {
        let state = lock(&self.0);
        if let Some(error) = &state.first_mismatch {
            return Err(SourceError::Other(error.clone()));
        }
        for (index, transcript) in state.tape.sessions.iter().enumerate() {
            let Some(&position) = state.positions.get(index) else {
                return Err(SourceError::Other(format!(
                    "WebView session {index} never opened"
                )));
            };
            if let Some(step) = transcript.steps.get(position) {
                return Err(SourceError::Other(format!(
                    "WebView session {index} missing step {position}: {}",
                    diagnostic(&step.call)
                )));
            }
        }
        drop(state);
        Ok(())
    }

    fn replay<T: DeserializeOwned>(
        &self,
        index: usize,
        call: &WebViewCall,
    ) -> Result<T, SourceError> {
        let mut state = lock(&self.0);
        let Some(&position) = state.positions.get(index) else {
            return Err(state.mismatch(format!("WebView session {index} never opened")));
        };
        let Some(step) = state
            .tape
            .sessions
            .get(index)
            .and_then(|session| session.steps.get(position))
        else {
            return Err(state.mismatch(format!(
                "WebView session {index} unexpected step {position}: {}",
                diagnostic(call)
            )));
        };
        if step.call != *call {
            let details = difference(&step.call, call);
            return Err(state.mismatch(format!(
                "WebView session {index} step {position}: {details}"
            )));
        }
        let result = match &step.outcome {
            Ok(value) => Ok(T::deserialize(value).map_err(|_error| {
                state.mismatch(format!(
                    "WebView session {index} step {position}: invalid outcome"
                ))
            })?),
            Err(error) => Err(decode_error(error)),
        };
        if let Some(cursor) = state.positions.get_mut(index) {
            *cursor += 1;
        }
        drop(state);
        result
    }
}

#[async_trait]
impl WebView for TapeWebView {
    async fn open(&self, options: OpenOptions) -> Result<Box<dyn WebViewSession>, SourceError> {
        let mut state = lock(&self.0);
        let index = state.positions.len();
        let Some(transcript) = state.tape.sessions.get(index) else {
            return Err(state.mismatch(format!(
                "WebView unexpected session {index}: {}",
                diagnostic(&options)
            )));
        };
        if transcript.options != options {
            let details = difference(&transcript.options, &options);
            return Err(state.mismatch(format!("WebView session {index} open: {details}")));
        }
        let error = transcript.open_error.as_deref().map(decode_error);
        state.positions.push(0);
        drop(state);
        if let Some(error) = error {
            return Err(error);
        }
        Ok(Box::new(Session::Replay {
            view: self.clone(),
            index,
        }))
    }
}

pub struct RecordingWebView<W> {
    inner: W,
    tape: Arc<Mutex<WebViewTape>>,
}

impl<W: WebView> RecordingWebView<W> {
    #[must_use]
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            tape: Arc::default(),
        }
    }

    #[must_use]
    pub fn tape(&self) -> WebViewTape {
        lock(&self.tape).clone()
    }
}

#[async_trait]
impl<W: WebView> WebView for RecordingWebView<W> {
    async fn open(&self, options: OpenOptions) -> Result<Box<dyn WebViewSession>, SourceError> {
        let index = {
            let mut tape = lock(&self.tape);
            let index = tape.sessions.len();
            tape.sessions.push(WebViewSessionTranscript {
                options: options.clone(),
                open_error: Some("open incomplete".into()),
                steps: Vec::new(),
            });
            index
        };
        let result = self.inner.open(options).await;
        lock(&self.tape)
            .sessions
            .get_mut(index)
            .ok_or_else(|| SourceError::Other(format!("Missing WebView session {index}")))?
            .open_error = result.as_ref().err().map(message);
        Ok(Box::new(Session::Record {
            inner: result?,
            tape: Arc::clone(&self.tape),
            index,
        }))
    }
}

enum Session {
    Replay {
        view: TapeWebView,
        index: usize,
    },
    Record {
        inner: Box<dyn WebViewSession>,
        tape: Arc<Mutex<WebViewTape>>,
        index: usize,
    },
}

impl Session {
    async fn step<
        'a,
        T: Serialize + DeserializeOwned,
        F: Future<Output = Result<T, SourceError>>,
    >(
        &'a self,
        call: WebViewCall,
        invoke: impl FnOnce(&'a dyn WebViewSession) -> F,
    ) -> Result<T, SourceError> {
        match self {
            Self::Replay { view, index } => view.replay(*index, &call),
            Self::Record { inner, tape, index } => {
                let position = {
                    let mut tape = lock(tape);
                    let steps = &mut tape
                        .sessions
                        .get_mut(*index)
                        .ok_or_else(|| {
                            SourceError::Other(format!("Missing WebView session {index}"))
                        })?
                        .steps;
                    let position = steps.len();
                    steps.push(WebViewStep {
                        call,
                        outcome: Err("call incomplete".into()),
                    });
                    drop(tape);
                    position
                };
                let result = invoke(inner.as_ref()).await;
                let outcome = match &result {
                    Ok(value) => serde_json::to_value(value).map_err(|error| error.to_string()),
                    Err(error) => Err(message(error)),
                };
                lock(tape)
                    .sessions
                    .get_mut(*index)
                    .and_then(|session| session.steps.get_mut(position))
                    .ok_or_else(|| {
                        SourceError::Other(format!(
                            "Missing WebView session {index} step {position}"
                        ))
                    })?
                    .outcome = outcome;
                result
            }
        }
    }
}

#[async_trait]
impl WebViewSession for Session {
    async fn add_init_script(&self, script: &str) -> Result<(), SourceError> {
        self.step(
            WebViewCall::AddInitScript {
                script: script.into(),
            },
            |s| s.add_init_script(script),
        )
        .await
    }

    async fn add_intercept_rule(&self, rule: InterceptRule) -> Result<(), SourceError> {
        self.step(WebViewCall::AddInterceptRule { rule: rule.clone() }, |s| {
            s.add_intercept_rule(rule)
        })
        .await
    }

    async fn goto(
        &self,
        url: &str,
        headers: &[(String, String)],
        wait_until: WaitUntil,
    ) -> Result<(), SourceError> {
        self.step(
            WebViewCall::Goto {
                url: url.into(),
                headers: headers.to_vec(),
                wait_until,
            },
            |s| s.goto(url, headers, wait_until),
        )
        .await
    }

    async fn load_html(&self, base_url: &str, html: &str) -> Result<(), SourceError> {
        self.step(
            WebViewCall::LoadHtml {
                base_url: base_url.into(),
                html: html.into(),
            },
            |s| s.load_html(base_url, html),
        )
        .await
    }

    async fn wait_for_selector(&self, selector: &str, timeout_ms: u32) -> Result<(), SourceError> {
        self.step(
            WebViewCall::WaitForSelector {
                selector: selector.into(),
                timeout_ms,
            },
            |s| s.wait_for_selector(selector, timeout_ms),
        )
        .await
    }

    async fn wait_for_js(&self, expression: &str, timeout_ms: u32) -> Result<String, SourceError> {
        self.step(
            WebViewCall::WaitForJs {
                expression: expression.into(),
                timeout_ms,
            },
            |s| s.wait_for_js(expression, timeout_ms),
        )
        .await
    }

    async fn wait_for_request(
        &self,
        url_substring: Option<&str>,
        url_regex: Option<&str>,
        timeout_ms: u32,
    ) -> Result<CapturedRequest, SourceError> {
        self.step(
            WebViewCall::WaitForRequest {
                url_substring: url_substring.map(str::to_owned),
                url_regex: url_regex.map(str::to_owned),
                timeout_ms,
            },
            |s| s.wait_for_request(url_substring, url_regex, timeout_ms),
        )
        .await
    }

    async fn captured_requests(&self) -> Result<Vec<CapturedRequest>, SourceError> {
        self.step(
            WebViewCall::CapturedRequests,
            WebViewSession::captured_requests,
        )
        .await
    }

    async fn eval_js(&self, script: &str) -> Result<String, SourceError> {
        self.step(
            WebViewCall::EvalJs {
                script: script.into(),
            },
            |s| s.eval_js(script),
        )
        .await
    }

    async fn html(&self) -> Result<String, SourceError> {
        self.step(WebViewCall::Html, WebViewSession::html).await
    }

    async fn current_url(&self) -> Result<String, SourceError> {
        self.step(WebViewCall::CurrentUrl, WebViewSession::current_url)
            .await
    }

    async fn cookies(&self, url: Option<&str>) -> Result<Vec<Cookie>, SourceError> {
        self.step(
            WebViewCall::Cookies {
                url: url.map(str::to_owned),
            },
            |s| s.cookies(url),
        )
        .await
    }

    async fn close(&self) -> Result<(), SourceError> {
        self.step(WebViewCall::Close, WebViewSession::close).await
    }
}

#[cfg(test)]
mod tests;
