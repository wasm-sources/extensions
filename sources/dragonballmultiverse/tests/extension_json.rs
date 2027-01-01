use std::sync::Arc;

use dragonballmultiverse::Dragonballmultiverse;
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
        "en", "fr", "ja", "zh", "es", "it", "pt", "de", "pl", "nl", "tr", "pt-BR", "hu", "ga",
        "ca", "no", "ru", "ro", "eu", "lt", "hr", "ko", "fi", "he", "bg", "sv", "el", "es-419",
        "ar", "fil", "la", "da", "co", "br", "vec", "lmo", "fr_PA",
    ]
    .iter()
    .map(|lang| {
        Dragonballmultiverse::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
            .info()
            .id
    })
    .collect();
    assert_eq!(listed, built);
}
