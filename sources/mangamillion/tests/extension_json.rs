use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Source;
use mangamillion::Mangamillion;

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
        "en", "zh-TW", "th", "fr", "ko-KR", "es", "it", "de", "pt-BR", "es-MX", "zh-CN", "es-AR",
        "pl", "vi", "el", "sv", "tl", "id", "hi", "km", "tr", "zh-HK", "cs", "ru", "pt", "ar",
        "ca", "zu", "hu", "fi", "sr", "ro", "ms", "nl", "da", "no", "af", "am", "as", "be", "bg",
        "bho", "bo", "ceb", "cnr", "cy", "doi", "dv", "ee", "et", "eu", "ga", "gl", "gn", "gu",
        "haw", "he", "hmn", "hr", "hy", "ig", "ilo", "is", "ka", "kn", "kok", "la", "lb", "lg",
        "ln", "lo", "lt", "lus", "lv", "mai", "mg", "mi", "mk", "ml", "mn", "mni", "mr", "mt",
        "mww", "my", "ne", "nso", "ny", "or", "pa", "qu", "ro-MD", "rw", "sa", "sd", "si", "sk",
        "sl", "sm", "sn", "sw", "ta", "te", "ts", "uk", "xh", "yi", "yo",
    ]
    .iter()
    .map(|lang| {
        Mangamillion::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
            .info()
            .id
    })
    .collect();
    assert_eq!(listed, built);
}
