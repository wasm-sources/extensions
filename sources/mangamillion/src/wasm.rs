use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Sources, State, now_ms};
use ext_common::api::{Http, Package, Source};

use crate::Mangamillion;

const LANGS: &[&str] = &[
    "en", "zh-TW", "th", "fr", "ko-KR", "es", "it", "de", "pt-BR", "es-MX", "zh-CN", "es-AR", "pl",
    "vi", "el", "sv", "tl", "id", "hi", "km", "tr", "zh-HK", "cs", "ru", "pt", "ar", "ca", "zu",
    "hu", "fi", "sr", "ro", "ms", "nl", "da", "no", "af", "am", "as", "be", "bg", "bho", "bo",
    "ceb", "cnr", "cy", "doi", "dv", "ee", "et", "eu", "ga", "gl", "gn", "gu", "haw", "he", "hmn",
    "hr", "hy", "ig", "ilo", "is", "ka", "kn", "kok", "la", "lb", "lg", "ln", "lo", "lt", "lus",
    "lv", "mai", "mg", "mi", "mk", "ml", "mn", "mni", "mr", "mt", "mww", "my", "ne", "nso", "ny",
    "or", "pa", "qu", "ro-MD", "rw", "sa", "sd", "si", "sk", "sl", "sm", "sn", "sw", "ta", "te",
    "ts", "uk", "xh", "yi", "yo",
];

fn build(http: Arc<dyn Http>) -> Sources {
    std::iter::repeat_n(http, LANGS.len())
        .zip(LANGS)
        .map(|(http, lang)| {
            Box::new(Mangamillion::new(lang, Net::Host(http), Arc::new(now_ms))) as Box<dyn Source>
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
