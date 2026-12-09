use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Source;
use holonometria::Holonometria;

#[test]
fn extension_json_lists_the_built_sources() {
    let file: serde_json::Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let listed: Vec<i64> = file["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["id"].as_i64().unwrap())
        .collect();
    let built: Vec<i64> = ["en", "id", "ja"]
        .iter()
        .map(|lang| {
            Holonometria::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
                .info()
                .id
        })
        .collect();
    assert_eq!(listed, built);
}
