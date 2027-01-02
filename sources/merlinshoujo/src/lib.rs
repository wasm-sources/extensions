mod html;
mod sniper;

#[cfg(target_arch = "wasm32")]
mod wasm;

use ext_common::Net;

use crate::sniper::SniperConfig;
pub use crate::sniper::{Clock, SniperReader};

const SOURCE_ID: i64 = 1_299_870_075_510_457_006;

#[must_use]
pub fn create(net: Net, clock: Clock) -> SniperReader {
    SniperReader::new(
        SniperConfig {
            id: SOURCE_ID,
            name: "Merlin Shoujo",
            lang: "tr",
            base_url: "https://merlinshoujo.com",
        },
        net,
        clock,
    )
}
