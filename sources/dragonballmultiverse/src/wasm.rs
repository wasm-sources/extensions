use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Sources, State, now_ms};
use ext_common::api::{Http, Package, Source};

use crate::Dragonballmultiverse;

const LANGS: &[&str] = &[
    "en", "fr", "ja", "zh", "es", "it", "pt", "de", "pl", "nl", "tr", "pt-BR", "hu", "ga", "ca",
    "no", "ru", "ro", "eu", "lt", "hr", "ko", "fi", "he", "bg", "sv", "el", "es-419", "ar", "fil",
    "la", "da", "co", "br", "vec", "lmo", "fr_PA",
];

fn build(http: Arc<dyn Http>) -> Sources {
    std::iter::repeat_n(http, LANGS.len())
        .zip(LANGS)
        .map(|(http, lang)| {
            Box::new(Dragonballmultiverse::new(
                lang,
                Net::Host(http),
                Arc::new(now_ms),
            )) as Box<dyn Source>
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
