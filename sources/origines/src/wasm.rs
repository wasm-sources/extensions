use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{now_ms, sites};

use crate::Origines;
use crate::sites::Site;

ext_common::api::export_engine!(|descriptor, http| {
    sites(descriptor, &http, |site: Site, http| {
        Box::new(Origines::new(site, Net::Host(http), Arc::new(now_ms)))
    })
});
