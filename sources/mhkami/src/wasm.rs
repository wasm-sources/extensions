use std::sync::Arc;

use ext_common::Net;
use ext_common::api::guest::{Sources, State, now_ms};
use ext_common::api::{Http, Package};

use crate::{Kind, MHkami};

#[derive(serde::Deserialize)]
struct File {
    package: Package,
}

fn init(_descriptor: &str, http: Arc<dyn Http>) -> Result<State, String> {
    let file: File = serde_json::from_str(include_str!("../extension.json"))
        .map_err(|error| error.to_string())?;
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(now_ms);
    let sources: Sources = vec![
        Box::new(MHkami::new(
            Kind::Manshen,
            Net::Host(Arc::clone(&http)),
            Arc::clone(&clock),
        )),
        Box::new(MHkami::new(Kind::Yeman, Net::Host(http), clock)),
    ];
    Ok((file.package, sources))
}

ext_common::api::export_engine!(init);
