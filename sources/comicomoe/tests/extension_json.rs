use std::sync::Arc;

use comicomoe::Comicomoe;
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
        "ar", "bg", "bn", "ca", "cs", "da", "de", "el", "en", "es", "es-419", "fa", "fi", "fil",
        "fr", "he", "hi", "hu", "id", "it", "ja", "ko", "lt", "ms", "my", "nl", "no", "pl", "pt",
        "pt-BR", "ro", "ru", "sr", "sv", "th", "tr", "uk", "vi", "zh-Hans", "zh-Hant",
    ]
    .iter()
    .map(|lang| {
        Comicomoe::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
            .info()
            .id
    })
    .collect();
    assert_eq!(listed, built);
}
