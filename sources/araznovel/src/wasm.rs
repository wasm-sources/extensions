use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources};
use ext_common::api::{Http, WebView};

use crate::{ArazNovel, NAME};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.tr.araznovel",
    name: NAME,
    lang: "tr",
    version_code: 106_002,
    content_warning: 0,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(ArazNovel::new(Net::Host(http), webview))]
}

ext_common::api::export_webview_extension!(HEADER, build);
