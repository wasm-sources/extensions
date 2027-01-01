use crate::{Comikey, SOURCES};
use ext_common::Net;
use ext_common::api::guest::{Header, Sources, now_ms};
use ext_common::api::{Http, Source, WebView};
use std::sync::Arc;

const HEADER: Header = Header {
    pkg: "eu.kanade.tachiyomi.extension.all.comikey",
    name: "Comikey",
    lang: "all",
    version_code: 106_015,
    content_warning: 0,
};

fn build(http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Sources {
    std::iter::repeat_n((http, webview), SOURCES.len())
        .zip(SOURCES)
        .map(|((http, view), config)| -> Box<dyn Source> {
            Box::new(Comikey::new(config, Net::Host(http), view, now_ms))
        })
        .collect()
}

ext_common::api::export_webview_extension!(HEADER, build);
