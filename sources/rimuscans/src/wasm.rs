use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources, now_ms};
use ext_common::api::{Http, WebView};

use crate::{NAME, Rimuscans};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.fr.rimuscans",
    name: NAME,
    lang: "fr",
    version_code: 106_006,
    content_warning: 0,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(Rimuscans::with_webview(
        "fr",
        Net::Host(http),
        webview,
        Arc::new(now_ms),
    ))]
}

ext_common::api::export_webview_extension!(HEADER, build);
