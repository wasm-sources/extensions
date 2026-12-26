use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Header, Sources};
use ext_common::api::{Http, WebView};

use crate::{LXManga, NAME};

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.vi.lxhentai",
    name: NAME,
    lang: "vi",
    version_code: 106_049,
    content_warning: 2,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    vec![Box::new(LXManga::new(Net::Host(http), webview))]
}

ext_common::api::export_webview_extension!(HEADER, build);
