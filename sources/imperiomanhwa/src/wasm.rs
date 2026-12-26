use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{State, now_ms, sites};
use ext_common::api::{Http, WebView};

use crate::ImperioManhwa;
use crate::sites::Site;

fn init(descriptor: &str, http: Arc<dyn Http>, webview: Arc<dyn WebView>) -> Result<State, String> {
    sites(descriptor, &http, |site: Site, http| {
        Box::new(ImperioManhwa::new(
            site,
            Net::Host(http),
            webview.clone(),
            Arc::new(now_ms),
        ))
    })
}

ext_common::api::export_webview_engine!(init);
