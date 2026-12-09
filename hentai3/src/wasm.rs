use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Sources, State, now_ms};
use ext_common::api::{Http, Package, Source};

use crate::Hentai3;

const LANGS: &[&str] = &[
    "all", "ar", "bg", "ceb", "cs", "de", "en", "es", "fr", "hu", "id", "is", "it", "ja", "jv",
    "ko", "la", "my", "nl", "pl", "pt", "ru", "th", "tl", "tr", "uk", "vi", "zh",
];

fn build(http: Arc<dyn Http>) -> Sources {
    std::iter::repeat_n(http, LANGS.len())
        .zip(LANGS)
        .map(|(http, lang)| {
            Box::new(Hentai3::new(lang, Net::Host(http), Arc::new(now_ms))) as Box<dyn Source>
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
