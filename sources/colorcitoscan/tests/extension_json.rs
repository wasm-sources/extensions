use std::sync::Arc;

use colorcitoscan::{COLORCITO_SCAN_ID, COLORCITO_TOONS_ID, ColorcitoScan};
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
        (
            COLORCITO_SCAN_ID,
            "Colorcito Scan",
            "es",
            "https://coloresito.site",
        ),
        (
            COLORCITO_TOONS_ID,
            "Colorcito Toons",
            "es",
            "https://colorcitotoons.site",
        ),
    ]
    .into_iter()
    .map(|(id, name, lang, base_url)| {
        ColorcitoScan::with_site(
            id,
            name,
            lang,
            base_url,
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
        .info()
        .id
    })
    .collect();
    assert_eq!(listed, built);
}
