mod html;
mod sniper;

#[cfg(target_arch = "wasm32")]
mod wasm;

use ext_common::Net;

use crate::sniper::SniperConfig;
pub use crate::sniper::{Clock, SniperReader};

const SOURCE_ID: i64 = 5_482_001_737_512_782_358;

#[must_use]
pub fn create(net: Net, clock: Clock) -> SniperReader {
    SniperReader::new(
        SniperConfig {
            id: SOURCE_ID,
            name: "NabiManga",
            lang: "tr",
            base_url: "https://nabimanga.com",
        },
        net,
        clock,
    )
}
