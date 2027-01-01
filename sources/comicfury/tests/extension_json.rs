use std::sync::Arc;

use comicfury::Comicfury;
use ext_common::Net;
use ext_common::api::Source;

#[test]
fn extension_json_lists_the_built_sources() {
    let file: serde_json::Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let listed: Vec<i64> = file
        .get("sources")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source.get("id").unwrap().as_i64().unwrap())
        .collect();
    let built: Vec<i64> = [
        "all", "de", "en", "es", "fi", "fr", "it", "ja", "other", "pl", "pt-BR", "ru", "zh",
    ]
    .iter()
    .map(|lang| {
        Comicfury::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
            .info()
            .id
    })
    .collect();
    assert_eq!(listed, built);
}
