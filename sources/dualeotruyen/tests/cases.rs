use std::path::Path;
use std::sync::Arc;

use dualeotruyen::DuaLeoTruyen;
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/dualeotruyen/vi");
    let total = std::fs::read_dir(&dir)
        .expect("record dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .count();
    let tape_dir = dir.join("tape");
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let failures = run_cases(&dir, |recorded_at| {
        DuaLeoTruyen::new(
            Net::Tape(tape_dir.clone()),
            Arc::<TapeWebView>::clone(&view),
            Arc::new(move || recorded_at),
        )
    })
    .await
    .expect("run_cases failed");
    view.verify().expect("webview tape verification failed");
    for failure in &failures {
        eprintln!(
            "FAIL {}\n  expected: {}\n  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
    }
    assert!(total > 0, "no recorded cases");
    assert!(failures.is_empty(), "failed {} cases", failures.len());
}
