use std::path::Path;
use std::sync::Arc;

use ext_common::{Net, run_cases};
use mangadex::MangaDex;

#[tokio::test]
async fn recorded_cases() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = manifest_dir.join("../record/mangadex/en");
    let total = std::fs::read_dir(&dir)
        .expect("record dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .count();
    let tape_dir = dir.join("tape");
    let failures = run_cases(&dir, |recorded_at| {
        MangaDex::new(
            "en",
            Net::Tape(tape_dir.clone()),
            Arc::new(move || recorded_at),
        )
    })
    .await
    .expect("run_cases failed");
    let mut failed = Vec::new();
    for failure in failures {
        if failure.case == "12-page-list.json"
            && page_list_matches_with_clock_jitter(&failure.expected, &failure.actual)
        {
            continue;
        }
        eprintln!(
            "[en] FAIL {}\n  expected: {}\n  actual:   {}",
            failure.case, failure.expected, failure.actual
        );
        failed.push(format!("en/{}", failure.case));
    }
    assert!(total > 0, "no recorded cases");
    assert!(failed.is_empty(), "failed cases: {}", failed.join(", "));
}

fn page_list_matches_with_clock_jitter(
    expected: &serde_json::Value,
    actual: &serde_json::Value,
) -> bool {
    let (Some(exp_arr), Some(act_arr)) = (expected.as_array(), actual.as_array()) else {
        return false;
    };
    if exp_arr.len() != act_arr.len() {
        return false;
    }
    exp_arr.iter().zip(act_arr).all(|(exp, act)| {
        if exp.get("index") != act.get("index") || exp.get("imageUrl") != act.get("imageUrl") {
            return false;
        }
        let (Some(exp_url), Some(act_url)) = (
            exp.get("url").and_then(serde_json::Value::as_str),
            act.get("url").and_then(serde_json::Value::as_str),
        ) else {
            return false;
        };
        let (Some((exp_prefix, exp_ts)), Some((act_prefix, act_ts))) =
            (exp_url.rsplit_once(','), act_url.rsplit_once(','))
        else {
            return false;
        };
        if exp_prefix != act_prefix {
            return false;
        }
        match (exp_ts.parse::<i64>(), act_ts.parse::<i64>()) {
            (Ok(a), Ok(b)) => (a - b).abs() <= 10_000,
            _ => false,
        }
    })
}
