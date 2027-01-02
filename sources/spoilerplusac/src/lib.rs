mod html;
mod image;
mod spoilerplus;

#[cfg(target_arch = "wasm32")]
mod wasm;

use ext_common::Net;

use crate::spoilerplus::SpoilerPlusConfig;
pub use crate::spoilerplus::{Clock, SpoilerPlus};

const SOURCE_ID: i64 = 6_243_893_759_758_332_103;

#[must_use]
pub fn create(net: Net, clock: Clock) -> SpoilerPlus {
    SpoilerPlus::new(
        SpoilerPlusConfig {
            id: SOURCE_ID,
            name: "SpoilerPlus (unoriginal)",
            lang: "ja",
            default_base_url: "https://spoilerplus.ac",
        },
        net,
        clock,
    )
}
