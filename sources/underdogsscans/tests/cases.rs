use std::path::Path;
use std::sync::Arc;

use ext_common::{Net, run_cases};
use underdogsscans::UnderDogsScans;

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/underdogsscans/en");
    let tape_dir = dir.join("tape");
    let failures = run_cases(&dir, |recorded_at| {
        UnderDogsScans::new(Net::Tape(tape_dir.clone()), Arc::new(move || recorded_at))
    })
    .await
    .expect("run_cases failed");
    for failure in &failures {
        eprintln!(
            "FAIL {}\n  expected: {}\n  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
    }
    assert!(
        failures.is_empty(),
        "failed cases: {}",
        failures
            .iter()
            .map(|f| f.case.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
}
