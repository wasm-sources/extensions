use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Http;
use ext_common::api::guest::{State, now_ms, sites};

use crate::VineTheme;
use crate::sites::Site;

ext_common::api::export_engine!(
    |descriptor: &str, http: Arc<dyn Http>| -> Result<State, String> {
        sites(descriptor, &http, |site: Site, http| {
            Box::new(VineTheme::new(site, Net::Host(http), Arc::new(now_ms)))
        })
    }
);
