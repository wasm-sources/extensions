use std::sync::Arc;

use ext_common::Net;
use ext_common::api::Http;
use ext_common::api::guest::{State, sites};

use crate::ColorlibAnime;
use crate::sites::Site;

fn init(descriptor: &str, http: Arc<dyn Http>) -> Result<State, String> {
    sites(descriptor, &http, |site: Site, http| {
        Box::new(ColorlibAnime::new(site, Net::Host(http)))
    })
}

ext_common::api::export_engine!(init);
