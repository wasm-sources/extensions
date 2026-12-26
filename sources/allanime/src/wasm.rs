use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources, now_ms};
use ext_common::api::{Http, WebView};

use crate::{AllManga, NAME};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.en.allanime",
    name: NAME,
    lang: "en",
    version_code: 106_034,
    content_warning: 1,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(AllManga::new(Net::Host(http), webview, now_ms))]
}

ext_common::api::export_webview_extension!(HEADER, build);
