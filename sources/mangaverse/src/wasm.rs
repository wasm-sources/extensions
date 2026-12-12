use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{State, now_ms, sites};
use ext_common::api::{Descriptor, Http};

use crate::Mangaverse;
use crate::sites::Site;

fn is_multi(descriptor: &str) -> Result<bool, String> {
    let file: Descriptor<Site> =
        serde_json::from_str(descriptor).map_err(|error| error.to_string())?;
    Ok(file.package.pkg.ends_with(".mangamulti"))
}

ext_common::api::export_engine!(
    |descriptor: &str, http: Arc<dyn Http>| -> Result<State, String> {
        let multi = is_multi(descriptor)?;
        sites(descriptor, &http, |site: Site, http| {
            let net = Net::Host(http);
            let engine = if multi {
                Mangaverse::with_primary_lang(site, net, Arc::new(now_ms))
            } else {
                Mangaverse::new(site, net, Arc::new(now_ms))
            };
            Box::new(engine)
        })
    }
);
