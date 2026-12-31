use std::sync::Arc;

use ext_common::Net;
#[cfg(feature = "webview")]
use ext_common::api::WebView;
use ext_common::api::guest::{Sources, State};
use ext_common::api::{Http, Package};

use crate::Roxinha;

#[derive(serde::Deserialize)]
struct File {
    package: Package,
}

fn state(source: Roxinha) -> Result<State, String> {
    let file: File = serde_json::from_str(include_str!("../extension.json"))
        .map_err(|error| error.to_string())?;
    let sources: Sources = vec![Box::new(source)];
    Ok((file.package, sources))
}

#[cfg(not(feature = "webview"))]
fn init(_descriptor: &str, http: Arc<dyn Http>) -> Result<State, String> {
    state(Roxinha::new(
        "pt-BR",
        Net::Host(http),
        Arc::new(ext_common::api::guest::now_ms),
    ))
}

#[cfg(feature = "webview")]
fn init(
    _descriptor: &str,
    http: Arc<dyn Http>,
    webview: Arc<dyn WebView>,
) -> Result<State, String> {
    state(Roxinha::with_webview("pt-BR", Net::Host(http), webview))
}

#[cfg(not(feature = "webview"))]
ext_common::api::export_engine!(init);
#[cfg(feature = "webview")]
ext_common::api::export_webview_engine!(init);
