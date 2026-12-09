use std::path::Path;
use std::sync::Arc;

use ext_common::{Net, run_cases};
use hentaifox::HentaiFox;

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all_failures = Vec::new();
    for lang in ["en", "all"] {
        let dir = manifest_dir.join("../record/hentaifox").join(lang);
        let tape_dir = dir.join("tape");
        let failures = run_cases(&dir, |recorded_at| {
            HentaiFox::new(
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
            all_failures.push(format!("{lang}/{}", failure.case));
        }
    }
    assert!(
        all_failures.is_empty(),
        "failed cases: {}",
        all_failures.join(", ")
    );
}
