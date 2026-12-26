use dilar::Dilar;
use ext_common::{Net, run_cases};
use std::path::Path;

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/dilar/ar");
    let failures = run_cases(&dir, |_| Dilar::new(Net::Tape(dir.join("tape"))))
        .await
        .unwrap();
    assert!(failures.is_empty(), "{failures:#?}");
}
