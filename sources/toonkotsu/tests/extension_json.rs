use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Source;
use toonkotsu::Toonkotsu;

#[test]
fn extension_json_lists_the_built_sources() {
    let file: serde_json::Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let listed: Vec<i64> = file["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["id"].as_i64().unwrap())
        .collect();
    let built = vec![
        Toonkotsu::new(Net::Tape("unused".into()), Arc::new(|| 0))
            .info()
            .id,
    ];
    assert_eq!(listed, built);
}
