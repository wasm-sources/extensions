use serde_json::json;

use super::{WebViewCall as Call, *};
use crate::api::UnsupportedWebView;
use crate::webview::{
    TurnstileOptions, capture_request, cookies_for_url, eval_on_page, local_storage_item,
    render_html, turnstile_token,
};

const URL: &str = "https://example.org/reader";

fn headers() -> Vec<(String, String)> {
    vec![("Referer".into(), "https://example.org/".into())]
}

fn options() -> OpenOptions {
    OpenOptions::default()
        .timeout_ms(4321)
        .viewport(800, 600)
        .user_agent("Reader")
}

fn ok(call: Call, value: impl Serialize) -> WebViewStep {
    WebViewStep {
        call,
        outcome: Ok(json!(value)),
    }
}

fn fail(call: Call, reason: &str) -> WebViewStep {
    WebViewStep {
        call,
        outcome: Err(reason.into()),
    }
}

fn goto(wait_until: WaitUntil) -> WebViewStep {
    ok(
        Call::Goto {
            url: URL.into(),
            headers: headers(),
            wait_until,
        },
        (),
    )
}

fn transcript(steps: Vec<WebViewStep>) -> WebViewSessionTranscript {
    WebViewSessionTranscript {
        options: options(),
        open_error: None,
        steps,
    }
}

fn request() -> CapturedRequest {
    CapturedRequest {
        url: "https://example.org/api".into(),
        method: "POST".into(),
        headers: headers(),
        post_data: Some("id=1".into()),
        status: Some(200),
        response_headers: vec![("Content-Type".into(), "application/octet-stream".into())],
        response_body: Some(vec![0, 255]),
    }
}

#[tokio::test]
async fn record_and_replay_interleaved_sessions() -> Result<(), SourceError> {
    let original = WebViewTape {
        sessions: vec![
            transcript(vec![
                ok(
                    Call::AddInitScript {
                        script: "init()".into(),
                    },
                    (),
                ),
                goto(WaitUntil::Load),
                ok(
                    Call::WaitForJs {
                        expression: "ready".into(),
                        timeout_ms: 500,
                    },
                    "true",
                ),
                ok(Call::CurrentUrl, URL),
                ok(Call::CapturedRequests, [request()]),
                ok(Call::Close, ()),
            ]),
            transcript(vec![
                goto(WaitUntil::NetworkIdle),
                fail(
                    Call::EvalJs {
                        script: "read()".into(),
                    },
                    "failed",
                ),
                ok(Call::Close, ()),
            ]),
        ],
    };
    let playback = TapeWebView::new(original.clone());
    let recorder = RecordingWebView::new(playback.clone());
    let session = recorder.open(options()).await?;
    session.add_init_script("init()").await?;
    session.goto(URL, &headers(), WaitUntil::Load).await?;
    assert_eq!(
        eval_on_page(
            &recorder,
            URL,
            &headers(),
            WaitUntil::NetworkIdle,
            "read()",
            options()
        )
        .await,
        Err(SourceError::Other("failed".into()))
    );
    assert_eq!(session.wait_for_js("ready", 500).await?, "true");
    assert_eq!(session.current_url().await?, URL);
    assert_eq!(session.captured_requests().await?, [request()]);
    session.close().await?;
    playback.verify()?;
    let encoded = serde_json::to_string(&recorder.tape()).unwrap();
    let decoded: WebViewTape = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, original);
    Ok(())
}

#[tokio::test]
async fn open_failure_round_trips() {
    let recorder = RecordingWebView::new(UnsupportedWebView);
    assert!(matches!(
        recorder.open(options()).await,
        Err(SourceError::Unsupported)
    ));
    let view = TapeWebView::new(recorder.tape());
    assert!(matches!(
        view.open(options()).await,
        Err(SourceError::Unsupported)
    ));
    view.verify().unwrap();
}

#[tokio::test]
async fn mismatches_do_not_consume_the_next_call() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![transcript(vec![goto(WaitUntil::Load), ok(Call::Close, ())])],
    });
    assert!(
        view.verify()
            .unwrap_err()
            .to_string()
            .contains("never opened")
    );
    let session = view.open(options()).await?;
    let error = session.html().await.unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("session 0 step 0")
            && message.contains("goto")
            && message.contains("html")
    );
    let second = session
        .goto(URL, &[], WaitUntil::Load)
        .await
        .unwrap_err()
        .to_string();
    assert!(second.contains("headers") && second.contains("Referer"));
    session.goto(URL, &headers(), WaitUntil::Load).await?;
    session.close().await?;
    assert_eq!(view.clone().verify(), Err(error));
    Ok(())
}

#[tokio::test]
async fn swallowed_open_mismatches_and_extra_sessions_fail_verification() -> Result<(), SourceError>
{
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![transcript(vec![])],
    });
    let error = view.open(OpenOptions::default()).await.err().unwrap();
    assert!(
        error.to_string().contains("session 0 open") && error.to_string().contains("timeoutMs")
    );
    view.open(options()).await?;
    assert_eq!(view.verify(), Err(error));

    let empty = TapeWebView::new(WebViewTape::default());
    let extra = empty.open(options()).await.err().unwrap();
    assert!(extra.to_string().contains("unexpected session 0"));
    assert_eq!(empty.verify(), Err(extra));
    Ok(())
}

#[tokio::test]
async fn missing_step_can_be_completed_but_extra_step_is_permanent() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![transcript(vec![ok(Call::Close, ())])],
    });
    let session = view.open(options()).await?;
    assert!(view.verify().unwrap_err().to_string().contains("close"));
    session.close().await?;
    view.verify()?;
    let error = session.close().await.unwrap_err();
    assert!(error.to_string().contains("session 0 unexpected step 1"));
    assert_eq!(view.verify(), Err(error));
    Ok(())
}

#[tokio::test]
async fn mismatch_redacts_both_sets_of_headers_even_after_retry() -> Result<(), SourceError> {
    let private = |value: &str| {
        [
            "Authorization",
            "COOKIE",
            "Set-Cookie",
            "Proxy-Authorization",
            "X-Api-Key",
            "x-auth-token",
        ]
        .map(|name| (name.to_owned(), value.to_owned()))
        .to_vec()
    };
    let expected = private("private-expected");
    let actual = private("private-actual");
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![transcript(vec![ok(
            Call::Goto {
                url: URL.into(),
                headers: expected.clone(),
                wait_until: WaitUntil::Load,
            },
            (),
        )])],
    });
    let session = view.open(options()).await?;
    let missing = view.verify().unwrap_err().to_string();
    assert!(missing.contains("[redacted]") && !missing.contains("private-"));
    let error = session
        .goto(URL, &actual, WaitUntil::Load)
        .await
        .unwrap_err();
    let message = error.to_string();
    assert!(message.contains("session 0 step 0") && message.contains("headers"));
    assert_eq!(message.matches("[redacted]").count(), 12);
    assert!(!message.contains("private-"));
    session.goto(URL, &expected, WaitUntil::Load).await?;
    assert_eq!(view.verify(), Err(error));
    let extra = session
        .goto(URL, &actual, WaitUntil::Load)
        .await
        .unwrap_err()
        .to_string();
    assert!(extra.contains("[redacted]") && !extra.contains("private-"));
    Ok(())
}

#[tokio::test]
async fn long_html_and_scripts_are_bounded_in_diagnostics() -> Result<(), SourceError> {
    let html = format!("{}hidden", "本".repeat(500));
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![transcript(vec![ok(
            Call::LoadHtml {
                base_url: URL.into(),
                html: html.clone(),
            },
            (),
        )])],
    });
    let session = view.open(options()).await?;
    let error = session
        .eval_js(&format!("{}hidden", "x".repeat(400)))
        .await
        .unwrap_err();
    let message = error.to_string();
    assert!(message.contains("html") && message.contains("script"));
    assert!(message.contains("506 chars") && message.contains("406 chars"));
    assert!(!message.contains("hidden") && message.chars().count() < 450);
    session.load_html(URL, &html).await?;
    assert_eq!(view.verify(), Err(error));
    Ok(())
}

#[tokio::test]
async fn rendering_waits_and_evaluation_returns_raw_json() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![
            transcript(vec![
                goto(WaitUntil::NetworkIdle),
                ok(
                    Call::WaitForSelector {
                        selector: "#pages".into(),
                        timeout_ms: 4321,
                    },
                    (),
                ),
                ok(Call::Html, "<html/>"),
                ok(Call::Close, ()),
            ]),
            transcript(vec![
                goto(WaitUntil::Load),
                ok(
                    Call::EvalJs {
                        script: "pages".into(),
                    },
                    "[1,2]",
                ),
                ok(Call::Close, ()),
            ]),
        ],
    });
    assert_eq!(
        render_html(
            &view,
            URL,
            &headers(),
            WaitUntil::NetworkIdle,
            Some("#pages"),
            options()
        )
        .await?,
        "<html/>"
    );
    assert_eq!(
        eval_on_page(&view, URL, &headers(), WaitUntil::Load, "pages", options()).await?,
        "[1,2]"
    );
    view.verify()
}

#[tokio::test]
async fn capture_before_navigation_and_cookies_for_origin() -> Result<(), SourceError> {
    let rule = InterceptRule::capture_body_substring("/api");
    let cookie = Cookie {
        name: "id".into(),
        value: "1".into(),
        domain: "example.org".into(),
        path: "/".into(),
        secure: true,
        http_only: true,
        expires: None,
    };
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![
            transcript(vec![
                ok(Call::AddInterceptRule { rule: rule.clone() }, ()),
                goto(WaitUntil::DomContentLoaded),
                ok(
                    Call::WaitForRequest {
                        url_substring: None,
                        url_regex: Some("/api$".into()),
                        timeout_ms: 4321,
                    },
                    request(),
                ),
                ok(Call::Close, ()),
            ]),
            transcript(vec![
                goto(WaitUntil::Load),
                ok(
                    Call::Cookies {
                        url: Some(URL.into()),
                    },
                    [&cookie],
                ),
                ok(Call::Close, ()),
            ]),
        ],
    });
    let recorder = RecordingWebView::new(view.clone());
    assert_eq!(
        capture_request(
            &recorder,
            URL,
            &headers(),
            rule,
            None,
            Some("/api$"),
            options()
        )
        .await?,
        request()
    );
    assert_eq!(
        cookies_for_url(&recorder, URL, &headers(), WaitUntil::Load, options()).await?,
        [cookie]
    );
    assert_eq!(recorder.tape(), lock(&view.0).tape);
    view.verify()
}

#[tokio::test]
async fn storage_quotes_keys_and_distinguishes_absent_values() -> Result<(), SourceError> {
    for (raw, expected) in [(r#""hello\nworld""#, Some("hello\nworld")), ("null", None)] {
        let view = TapeWebView::new(WebViewTape {
            sessions: vec![WebViewSessionTranscript {
                options: OpenOptions::default().timeout_ms(1000),
                open_error: None,
                steps: vec![
                    ok(
                        Call::LoadHtml {
                            base_url: URL.into(),
                            html: r#"<link rel="icon" href="data:,">"#.into(),
                        },
                        (),
                    ),
                    ok(
                        Call::EvalJs {
                            script: r#"localStorage.getItem("k\"\n")"#.into(),
                        },
                        raw,
                    ),
                    ok(Call::Close, ()),
                ],
            }],
        });
        assert_eq!(
            local_storage_item(&view, URL, "k\"\n", 1000)
                .await?
                .as_deref(),
            expected
        );
        view.verify()?;
    }
    Ok(())
}

#[tokio::test]
async fn close_runs_on_failure_and_preserves_primary_error() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![
            transcript(vec![
                fail(goto(WaitUntil::Load).call, "navigation failed"),
                fail(Call::Close, "close failed"),
            ]),
            transcript(vec![
                goto(WaitUntil::Load),
                ok(Call::Html, "ok"),
                fail(Call::Close, "close failed"),
            ]),
        ],
    });
    for error in ["navigation failed", "close failed"] {
        assert_eq!(
            render_html(&view, URL, &headers(), WaitUntil::Load, None, options()).await,
            Err(SourceError::Other(error.into()))
        );
    }
    view.verify()
}

#[tokio::test]
async fn turnstile_token_returns_token_and_maps_error() -> Result<(), SourceError> {
    let expected_html = r##"<!DOCTYPE html><html><head><link rel="icon" href="data:,"></head><body><div id="challenge"></div><script>function onTurnstileLoad(){const o={sitekey:"site-key",appearance:"interaction-only",callback:t=>{window.__turnstileResult={ok:t};},"error-callback":e=>{window.__turnstileResult={err:String(e||"unknown")};},"expired-callback":()=>{window.__turnstileResult={err:"expired"};},"timeout-callback":()=>{window.__turnstileResult={err:"timeout"};}};const a="read";if(a!==null)o.action=a;const c=null;if(c!==null)o.cData=c;turnstile.render("#challenge",o);}</script><script src="https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&amp;onload=onTurnstileLoad" onerror="window.__turnstileResult={err:'script_load_failed'}"></script></body></html>"##;
    let view = TapeWebView::new(WebViewTape {
        sessions: vec![
            WebViewSessionTranscript {
                options: OpenOptions::default().timeout_ms(120_000),
                open_error: None,
                steps: vec![
                    ok(
                        Call::LoadHtml {
                            base_url: URL.into(),
                            html: expected_html.into(),
                        },
                        (),
                    ),
                    ok(
                        Call::WaitForJs {
                            expression: "window.__turnstileResult || null".into(),
                            timeout_ms: 120_000,
                        },
                        r#"{"ok":"tok-123"}"#,
                    ),
                    ok(Call::Close, ()),
                ],
            },
            WebViewSessionTranscript {
                options: OpenOptions::default().timeout_ms(5_000),
                open_error: None,
                steps: vec![
                    ok(
                        Call::LoadHtml {
                            base_url: URL.into(),
                            html: expected_html.into(),
                        },
                        (),
                    ),
                    ok(
                        Call::WaitForJs {
                            expression: "window.__turnstileResult || null".into(),
                            timeout_ms: 5_000,
                        },
                        r#"{"err":"timeout"}"#,
                    ),
                    ok(Call::Close, ()),
                ],
            },
        ],
    });
    let opts = TurnstileOptions {
        action: Some("read".into()),
        ..TurnstileOptions::default()
    };
    assert_eq!(
        turnstile_token(&view, URL, "site-key", opts.clone()).await?,
        "tok-123"
    );
    let err = turnstile_token(
        &view,
        URL,
        "site-key",
        TurnstileOptions {
            timeout_ms: 5_000,
            ..opts
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.to_string(), "Captcha Failed! (code: timeout)");
    view.verify()
}
