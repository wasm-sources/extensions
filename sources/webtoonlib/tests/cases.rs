use std::path::Path;
use std::sync::Arc;

use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, run_cases};
use webtoonlib::WebtoonLib;

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/webtoonlib/en");
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    assert_eq!(
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
            .count(),
        15
    );
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |_| {
        WebtoonLib::new(Net::Tape(tape.clone()), Arc::<TapeWebView>::clone(&view))
    })
    .await
    .unwrap();
    view.verify().unwrap();
    let failed: Vec<_> = failures.iter().map(|failure| &failure.case).collect();
    assert!(failed.is_empty(), "Failed recordings: {failed:?}");
}
