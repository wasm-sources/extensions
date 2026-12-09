use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Http;
use ext_common::api::guest::{State, now_ms, sites};

use crate::UzayManga;
use crate::sites::Site;

fn init(descriptor: &str, http: Arc<dyn Http>) -> Result<State, String> {
    sites(descriptor, &http, |site: Site, http| {
        Box::new(UzayManga::new(site, Net::Host(http), Arc::new(now_ms)))
    })
}

ext_common::api::export_engine!(init);
