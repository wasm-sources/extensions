use std::path::Path;
use std::sync::Arc;

use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, run_cases};
use spyfakku::SpyFakku;

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/spyfakku/en");
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |_| {
        SpyFakku::new(Net::Tape(tape.clone()), Arc::<TapeWebView>::clone(&view))
    })
    .await
    .unwrap();
    view.verify().unwrap();
    assert!(failures.is_empty(), "{failures:?}");
}
