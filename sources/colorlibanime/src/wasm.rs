use ext_common::Net;
use ext_common::api::guest::sites;

use crate::ColorlibAnime;
use crate::sites::Site;

ext_common::api::export_engine!(|descriptor, http| {
    sites(descriptor, &http, |site: Site, http| {
        Box::new(ColorlibAnime::new(site, Net::Host(http)))
    })
});
