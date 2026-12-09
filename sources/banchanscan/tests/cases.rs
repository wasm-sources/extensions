use std::path::Path;

use banchanscan::BanchanScan;
use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/banchanscan/fr");
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |_| BanchanScan::new(Net::Tape(tape.clone())))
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
