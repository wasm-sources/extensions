use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources};
use ext_common::api::{Http, WebView};

use crate::{NAME, WebtoonLib};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.en.webtoonlib",
    name: NAME,
    lang: "en",
    version_code: 106_004,
    content_warning: 1,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(WebtoonLib::new(Net::Host(http), webview))]
}

ext_common::api::export_webview_extension!(HEADER, build);
