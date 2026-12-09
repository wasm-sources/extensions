use blossomscans::BlossomScans;
use ext_common::Net;
use ext_common::api::Source;

#[test]
fn extension_json_lists_the_built_source() {
    let file: serde_json::Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let sources = file["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 1);
    let source = BlossomScans::new(Net::Tape("unused".into()), std::sync::Arc::new(|| 0));
    let info = source.info();
    assert_eq!(sources[0]["id"].as_i64(), Some(info.id));
    assert_eq!(sources[0]["name"].as_str(), Some(info.name.as_str()));
    assert_eq!(sources[0]["lang"].as_str(), Some(info.lang.as_str()));
    assert_eq!(sources[0]["baseUrl"].as_str(), info.base_url.as_deref());
}
