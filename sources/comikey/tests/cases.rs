use comikey::{Comikey, SOURCES};
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, run_cases};
use std::path::Path;
use std::sync::Arc;

#[tokio::test]
async fn recorded_cases() {
    for (config, lang) in SOURCES.into_iter().zip(["en", "es", "id", "pt-BR"]) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../record/comikey")
            .join(lang);
        let view = Arc::new(TapeWebView::new(WebViewTape::default()));
        let tape = dir.join("tape");
        let failures = run_cases(&dir, |recorded_at| {
            Comikey::new(
                config,
                Net::Tape(tape.clone()),
                Arc::<TapeWebView>::clone(&view),
                move || recorded_at,
            )
        })
        .await
        .unwrap();
        view.verify().unwrap();
        let failed: Vec<_> = failures.iter().map(|failure| &failure.case).collect();
        assert!(failed.is_empty(), "{lang} failed recordings: {failed:?}");
    }
}
