use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Sources, State, now_ms};
use ext_common::api::{Http, Package, Source};

use crate::{COLORCITO_SCAN_ID, COLORCITO_TOONS_ID, ColorcitoScan};

fn build(http: Arc<dyn Http>) -> Sources {
    let sites = [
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
    ];
    std::iter::repeat_n(http, sites.len())
        .zip(sites)
        .map(|(http, (id, name, lang, base_url))| -> Box<dyn Source> {
            Box::new(ColorcitoScan::with_site(
                id,
                name,
                lang,
                base_url,
                Net::Host(http),
                Arc::new(now_ms),
            ))
        })
        .collect()
}

#[derive(serde::Deserialize)]
struct File {
    package: Package,
}

fn init(_descriptor: &str, http: Arc<dyn Http>) -> Result<State, String> {
    let file: File = serde_json::from_str(include_str!("../extension.json"))
        .map_err(|error| error.to_string())?;
    Ok((file.package, build(http)))
}

ext_common::api::export_engine!(init);
