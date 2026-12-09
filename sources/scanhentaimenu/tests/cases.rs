use std::path::Path;

use ext_common::{Net, run_cases};
use scanhentaimenu::XManga;

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/scanhentaimenu/fr");
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |_| XManga::new(Net::Tape(tape.clone())))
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
