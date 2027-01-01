use std::path::Path;
use std::sync::Arc;

use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, run_cases};
use mangarawbest::MangarawBest;

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/mangarawbest/ja");
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |recorded_at| {
        MangarawBest::new(
            Net::Tape(tape.clone()),
            Arc::<TapeWebView>::clone(&view),
            move || recorded_at,
        )
    })
    .await
    .unwrap();
    view.verify().unwrap();
    let failed: Vec<_> = failures.iter().map(|failure| &failure.case).collect();
    assert!(failed.is_empty(), "Failed recordings: {failed:?}");
}
