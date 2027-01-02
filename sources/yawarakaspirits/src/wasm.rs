use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Sources, State, now_ms};
use ext_common::api::{Http, Package};

use crate::YawarakaSpirits;

#[derive(serde::Deserialize)]
struct File {
    package: Package,
}

fn init(_descriptor: &str, http: Arc<dyn Http>) -> Result<State, String> {
    let file: File = serde_json::from_str(include_str!("../extension.json"))
        .map_err(|error| error.to_string())?;
    let sources: Sources = vec![Box::new(YawarakaSpirits::new(
        Net::Host(http),
        Arc::new(now_ms),
    ))];
    Ok((file.package, sources))
}

ext_common::api::export_engine!(init);
