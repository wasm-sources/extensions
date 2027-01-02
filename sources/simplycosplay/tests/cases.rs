use std::path::Path;

use ext_common::{Net, run_cases};
use simplycosplay::SimplyCosplay;

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = manifest_dir.join("../record/simplycosplay/all");
    let total = std::fs::read_dir(&dir)
        .expect("record dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .count();
    let tape_dir = dir.join("tape");
    let failures = run_cases(&dir, |_| SimplyCosplay::new(Net::Tape(tape_dir.clone())))
        .await
        .expect("run_cases failed");
    let mut failed = Vec::new();
    for failure in failures {
        eprintln!(
            "[all] FAIL {}\n  expected: {}\n  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
        failed.push(failure.case);
    }
    assert!(total > 0, "no recorded cases");
    assert!(failed.is_empty(), "failed cases: {}", failed.join(", "));
}
