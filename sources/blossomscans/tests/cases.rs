use std::path::Path;

use blossomscans::BlossomScans;
use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/blossomscans/fr");
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |recorded_at| {
        BlossomScans::new(
            Net::Tape(tape.clone()),
            std::sync::Arc::new(move || recorded_at),
        )
    })
    .await
    .expect("run recorded cases");
    for failure in &failures {
        eprintln!(
            "FAIL {}
  expected: {}
  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
    }
    assert!(
        failures.is_empty(),
        "{} recorded cases failed",
        failures.len()
    );
}
