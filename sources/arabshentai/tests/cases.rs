use std::path::Path;

use arabshentai::ArabsHentai;
use ext_common::{Net, run_cases};

#[tokio::test]
async fn recorded_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/arabshentai/ar");
    assert!(dir.join("01-info.json").is_file());
    let failures = run_cases(&dir, |_| ArabsHentai::new(Net::Tape(dir.join("tape"))))
        .await
        .expect("replay recorded cases");
    assert!(failures.is_empty(), "{failures:#?}");
}
