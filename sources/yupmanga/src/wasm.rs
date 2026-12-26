use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources};
use ext_common::api::{Http, WebView};

use crate::{NAME, Yupmanga};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.es.yupmanga",
    name: NAME,
    lang: "es",
    version_code: 106_005,
    content_warning: 1,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(Yupmanga::new(Net::Host(http), webview))]
}

ext_common::api::export_webview_extension!(HEADER, build);
