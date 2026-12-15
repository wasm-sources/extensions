use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Sources, State, now_ms};
use ext_common::api::{Http, Package, Source};

use crate::Comicomoe;

const LANGS: &[&str] = &[
    "ar", "bg", "bn", "ca", "cs", "da", "de", "el", "en", "es", "es-419", "fa", "fi", "fil", "fr",
    "he", "hi", "hu", "id", "it", "ja", "ko", "lt", "ms", "my", "nl", "no", "pl", "pt", "pt-BR",
    "ro", "ru", "sr", "sv", "th", "tr", "uk", "vi", "zh-Hans", "zh-Hant",
];

fn build(http: Arc<dyn Http>) -> Sources {
    std::iter::repeat_n(http, LANGS.len())
        .zip(LANGS)
        .map(|(http, lang)| {
            Box::new(Comicomoe::new(lang, Net::Host(http), Arc::new(now_ms))) as Box<dyn Source>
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
