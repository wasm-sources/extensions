use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources, now_ms};
use ext_common::api::{Http, WebView};

use crate::{DamCoNuong, NAME};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.vi.damconuong",
    name: NAME,
    lang: "vi",
    version_code: 107_025,
    content_warning: 2,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(DamCoNuong::new(
        Net::Host(http),
        webview,
        Arc::new(now_ms),
    ))]
}

ext_common::api::export_webview_extension!(HEADER, build);
