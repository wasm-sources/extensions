use std::path::Path;
use std::sync::Arc;

use ext_common::{Net, run_cases};
use madara::Madara;
use madara::sites::descriptor;

const LEGACY_SKIPPED: &[&str] = &[
    "cocomic",
    "doodmanga",
    "fleurblanche",
    "goodtoon",
    "jellycomics",
    "madaradex",
    "mangahot",
    "mangastarz",
    "manhuabug",
    "manhwabreakup",
    "manhwadashraw",
    "merlinmanga",
    "portalyaoi",
];

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all_failures = Vec::new();
    let mut replayed = 0;
    for entry in std::fs::read_dir(manifest_dir.join("sites")).unwrap() {
        let path = entry.unwrap().path();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        if LEGACY_SKIPPED.contains(&stem.as_str()) {
            continue;
        }
        for site in descriptor(&path).unwrap().sites {
            let dir = manifest_dir.join("../record").join(&stem).join(&site.lang);
            if !dir.is_dir() {
                continue;
            }
            replayed += 1;
            let tape_dir = dir.join("tape");
            let failures = run_cases(&dir, |recorded_at| {
                Madara::new(
                    site.clone(),
                    Net::Tape(tape_dir.clone()),
                    Arc::new(move || recorded_at),
                )
            })
            .await
            .expect("run_cases failed");
            for failure in failures {
                eprintln!(
                    "[{stem}] FAIL {}\n  expected: {}\n  actual:   {}",
                    failure.case, failure.expected, failure.actual
                );
                all_failures.push(format!("{stem}/{}", failure.case));
            }
        }
    }
    assert_eq!(replayed, 54);
    assert!(
        all_failures.is_empty(),
        "failed cases: {}",
        all_failures.join(", ")
    );
}
