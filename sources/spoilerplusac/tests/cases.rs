use std::path::Path;
use std::sync::Arc;

use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = manifest_dir.join("../record/spoilerplusac/ja");
    let total = std::fs::read_dir(&dir)
        .expect("record dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .count();
    let tape_dir = dir.join("tape");
    let failures = run_cases(&dir, |recorded_at| {
        spoilerplusac::create(Net::Tape(tape_dir.clone()), Arc::new(move || recorded_at))
    })
    .await
    .expect("run_cases failed");
    for failure in &failures {
        eprintln!(
            "[ja] FAIL {}\n  expected: {}\n  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
    }
    assert!(total > 0, "no recorded cases");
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
