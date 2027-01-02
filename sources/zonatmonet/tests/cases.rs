use std::path::Path;

use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = manifest_dir.join("../record/zonatmonet/es");
    let total = std::fs::read_dir(&dir)
        .expect("record dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .count();
    let tape_dir = dir.join("tape");
    let failures = run_cases(&dir, |_recorded_at| {
        zonatmonet::create(Net::Tape(tape_dir.clone()))
    })
    .await
    .expect("run_cases failed");
    for failure in &failures {
        eprintln!(
            "[es] FAIL {}\n  expected: {}\n  actual:   {}",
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
