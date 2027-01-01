use std::path::Path;
use std::sync::Arc;

use ext_common::{Net, run_cases};
use roxinha::Roxinha;

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut failed = Vec::new();
    let mut total = 0;
    for lang in ["pt-BR"] {
        let dir = manifest_dir.join("../record/roxinha").join(lang);
        total += std::fs::read_dir(&dir)
            .expect("record dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .count();
        let tape_dir = dir.join("tape");
        let failures = run_cases(&dir, |_| {
            Roxinha::with_webview(
                lang,
                Net::Tape(tape_dir.clone()),
                Arc::new(ext_common::api::UnsupportedWebView),
            )
        })
        .await
        .expect("run_cases failed");
        for failure in failures {
            eprintln!(
                "[{lang}] FAIL {}\n  expected: {}\n  actual:   {}",
                failure.case, failure.expected, failure.actual
            );
            failed.push(format!("{lang}/{}", failure.case));
        }
    }
    assert!(total > 0, "no recorded cases");
    assert!(failed.is_empty(), "failed cases: {}", failed.join(", "));
}

#[tokio::test]
async fn signed_out_reader_requires_webview_login() {
    use ext_common::api::{OpenOptions, SChapter, Source, SourceError};
    use ext_common::webview_tape::{
        TapeWebView, WebViewCall, WebViewSessionTranscript, WebViewStep, WebViewTape,
    };
    let view = Arc::new(TapeWebView::new(WebViewTape {
        sessions: vec![WebViewSessionTranscript {
            options: OpenOptions::default().timeout_ms(10_000),
            open_error: None,
            steps: vec![
                WebViewStep {
                    call: WebViewCall::LoadHtml {
                        base_url: "https://roxinha.online".into(),
                        html: r#"<link rel="icon" href="data:,">"#.into(),
                    },
                    outcome: Ok(serde_json::Value::Null),
                },
                WebViewStep {
                    call: WebViewCall::EvalJs {
                        script: r#"localStorage.getItem("token")"#.into(),
                    },
                    outcome: Ok("null".into()),
                },
                WebViewStep {
                    call: WebViewCall::Close,
                    outcome: Ok(serde_json::Value::Null),
                },
            ],
        }],
    }));
    let source = Roxinha::with_webview(
        "pt-BR",
        Net::Tape("unused".into()),
        Arc::<TapeWebView>::clone(&view),
    );
    let error = source.page_list(&SChapter::default()).await.unwrap_err();
    assert_eq!(
        error,
        SourceError::Other("Faça login na WebView para ler os capítulos".into())
    );
    view.verify().unwrap();
}

#[tokio::test]
async fn http_reader_keeps_account_preferences() {
    use ext_common::api::{Preference, SChapter, Source, SourceError};
    let source = Roxinha::new("pt-BR", Net::Tape("unused".into()), Arc::new(|| 0));
    assert!(source.info().is_configurable);
    let keys = source
        .preferences()
        .await
        .unwrap()
        .into_iter()
        .filter_map(|preference| match preference {
            Preference::EditTextPreference { key, .. } => key,
            Preference::SwitchPreference { .. }
            | Preference::CheckBoxPreference { .. }
            | Preference::ListPreference { .. }
            | Preference::MultiSelectListPreference { .. } => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(keys, ["email", "password"]);
    let error = source.page_list(&SChapter::default()).await.unwrap_err();
    assert!(matches!(error, SourceError::Other(message) if message.contains("e-mail")));
}
