use std::sync::Arc;

use dualeotruyen::DuaLeoTruyen;
use ext_common::Net;
use ext_common::api::Source;
use ext_common::webview_tape::{TapeWebView, WebViewTape};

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
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let built = vec![
        DuaLeoTruyen::new(Net::Tape("unused".into()), view, Arc::new(|| 0))
            .info()
            .id,
    ];
    assert_eq!(listed, built);
}
