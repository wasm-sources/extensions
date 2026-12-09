use std::path::Path;

use ext_common::{Net, run_cases};
use hentairead::HentaiRead;

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/hentairead/en");
    assert!(
        dir.join("01-info.json").is_file(),
        "missing HentaiRead cases"
    );
    let tape = dir.join("tape");
    let failures = run_cases(&dir, |_| HentaiRead::new(Net::Tape(tape.clone())))
        .await
        .expect("run cases");
    for failure in &failures {
        eprintln!(
            "FAIL {}\n  expected: {}\n  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
    }
    assert!(
        failures.is_empty(),
        "{} recorded cases failed",
        failures.len()
    );
}
