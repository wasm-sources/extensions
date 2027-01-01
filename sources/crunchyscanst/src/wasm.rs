use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{now_ms, sites};

use crate::CrunchyScanSt;
use crate::sites::Site;

ext_common::api::export_webview_engine!(|descriptor, http, webview| {
    sites(descriptor, &http, |site: Site, http| {
        Box::new(CrunchyScanSt::new(
            site,
            Net::Host(http),
            Arc::clone(&webview),
            Arc::new(now_ms),
        ))
    })
});
