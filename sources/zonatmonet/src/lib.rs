mod dto;
mod filters;
mod zonatmo;

#[cfg(target_arch = "wasm32")]
mod wasm;

use ext_common::Net;

pub use crate::zonatmo::Zonatmo;
use crate::zonatmo::ZonatmoConfig;

const SOURCE_ID: i64 = 7_638_892_618_895_616_469;

#[must_use]
pub fn create(net: Net) -> Zonatmo {
    Zonatmo::new(
        ZonatmoConfig {
            id: SOURCE_ID,
            name: "ZonaTMO.net (unoriginal)",
            lang: "es",
            base_url: "https://zonatmo.net",
        },
        net,
    )
}
