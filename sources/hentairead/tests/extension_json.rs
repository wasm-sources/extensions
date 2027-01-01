use ext_common::Net;
use ext_common::api::Source;
use hentairead::HentaiRead;
use serde_json::{Value, json};

#[test]
fn extension_json_lists_the_built_source() {
    let file: Value =
        serde_json::from_str(include_str!("../extension.json")).expect("extension JSON");
    let source = HentaiRead::new(Net::Tape("unused".into()));
    let info = source.info();
    assert_eq!(
        *file.get("sources").unwrap(),
        json!([{
            "id": info.id,
            "name": info.name,
            "lang": info.lang,
            "baseUrl": info.base_url,
        }])
    );
}
