use std::path::Path;
use std::sync::Arc;

use comix::Comix;
use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = manifest_dir.join("../record/comix/en");
    let tape_dir = dir.join("tape");
    let failures = run_cases(&dir, |recorded_at| {
        Comix::new(Net::Tape(tape_dir.clone()), Arc::new(move || recorded_at))
    })
    .await
    .expect("run_cases failed");
    let mut failed = Vec::new();
    for failure in failures {
        eprintln!(
            "FAIL {}\n  expected: {}\n  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
        failed.push(failure.case);
    }
    assert!(failed.is_empty(), "failed cases: {}", failed.join(", "));
}
