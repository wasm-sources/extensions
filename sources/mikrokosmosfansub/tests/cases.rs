use std::path::Path;
use std::sync::Arc;

use ext_common::{Net, run_cases};
use mikrokosmosfansub::MikrokosmosFansub;

#[tokio::test]
#[ignore = "needs live re-recording after 1.7 initialized/description/genre changes"]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut failed = Vec::new();
    let mut total = 0;
    for lang in ["tr"] {
        let dir = manifest_dir.join("../record/mikrokosmosfansub").join(lang);
        total += std::fs::read_dir(&dir)
            .expect("record dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .count();
        let tape_dir = dir.join("tape");
        let failures = run_cases(&dir, |recorded_at| {
            MikrokosmosFansub::new(
                lang,
                Net::Tape(tape_dir.clone()),
                Arc::new(move || recorded_at),
            )
        })
        .await
        .expect("run_cases failed");
        for failure in failures {
            eprintln!(
                "[{lang}] FAIL {}\n  expected: {}\n  actual:   {}",
                failure.case, failure.expected, failure.actual
            );
            failed.push(format!("{lang}/{}", failure.case));
        }
    }
    assert!(total > 0, "no recorded cases");
    assert!(failed.is_empty(), "failed cases: {}", failed.join(", "));
}
