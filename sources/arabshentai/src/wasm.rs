use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::State;
use ext_common::api::{Http, Package};

use crate::ArabsHentai;

#[derive(serde::Deserialize)]
struct Manifest {
    package: Package,
}

fn init(_descriptor: &str, http: Arc<dyn Http>) -> Result<State, String> {
    let manifest: Manifest = serde_json::from_str(include_str!("../extension.json"))
        .map_err(|error| error.to_string())?;
    Ok((
        manifest.package,
        vec![Box::new(ArabsHentai::new(Net::Host(http)))],
    ))
}

ext_common::api::export_engine!(init);
