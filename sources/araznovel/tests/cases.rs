use std::path::Path;
use std::sync::Arc;

use araznovel::ArazNovel;
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/araznovel/tr");
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |_| {
        ArazNovel::new(Net::Tape(tape.clone()), Arc::<TapeWebView>::clone(&view))
    })
    .await
    .unwrap();
    view.verify().unwrap();
    let failed: Vec<_> = failures.iter().map(|failure| &failure.case).collect();
    assert!(failed.is_empty(), "Failed recordings: {failed:?}");
}
