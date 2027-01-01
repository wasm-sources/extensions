use babesrater::BabesRater;
use ext_common::Net;
use ext_common::api::Source;

#[test]
fn extension_json_lists_the_built_source() {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../extension.json")).unwrap();
    let source = BabesRater::new(Net::Tape("unused".into()));
    let info = source.info();
    assert_eq!(
        *manifest.get("sources").unwrap(),
        serde_json::json!([{
            "id": info.id,
            "name": info.name,
            "lang": info.lang,
            "baseUrl": info.base_url,
        }])
    );
}
