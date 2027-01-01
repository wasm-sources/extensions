use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Source;
use nebulascans::NebulaScans;

#[test]
fn extension_json_matches_source_info() {
    let file: serde_json::Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let source = NebulaScans::new("fr", Net::Tape("unused".into()), Arc::new(|| 0));
    let info = source.info();
    let entry = &file.get("sources").unwrap()[0];
    assert_eq!(entry["id"].as_i64(), Some(info.id));
    assert_eq!(entry["name"].as_str(), Some(info.name.as_str()));
    assert_eq!(entry["lang"].as_str(), Some(info.lang.as_str()));
    assert_eq!(entry["baseUrl"].as_str(), info.base_url.as_deref());
}
