use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources, now_ms};
use ext_common::api::{Http, WebView};

use crate::{MangarawBest, NAME};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.ja.mangarawbest",
    name: NAME,
    lang: "ja",
    version_code: 106_002,
    content_warning: 2,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(MangarawBest::new(
        Net::Host(http),
        webview,
        now_ms,
    ))]
}

ext_common::api::export_webview_extension!(HEADER, build);
