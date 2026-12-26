use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources, now_ms};
use ext_common::api::{Http, WebView};

use crate::{HentaiCube, NAME};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.vi.hentaicube",
    name: NAME,
    lang: "vi",
    version_code: 106_112,
    content_warning: 2,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(HentaiCube::new(Net::Host(http), webview, now_ms))]
}

ext_common::api::export_webview_extension!(HEADER, build);
