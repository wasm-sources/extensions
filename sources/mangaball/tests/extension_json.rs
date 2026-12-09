use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Source;
use mangaball::Mangaball;

#[test]
fn extension_json_lists_the_built_sources() {
    let file: serde_json::Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let listed: Vec<i64> = file["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["id"].as_i64().unwrap())
        .collect();
    let built: Vec<i64> = [
        "pl", "pt-BR", "ro", "ru", "sk", "sl", "sq", "sr", "sv", "ta", "th", "tr", "uk", "vi", "zh",
    ]
    .iter()
    .map(|lang| {
        Mangaball::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
            .info()
            .id
    })
    .collect();
    assert_eq!(listed, built);
}
