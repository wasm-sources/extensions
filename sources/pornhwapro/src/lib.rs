mod dto;
mod qwik;

#[cfg(target_arch = "wasm32")]
mod wasm;

use ext_common::Net;

use crate::qwik::QwikConfig;
pub use crate::qwik::{Clock, QwikKomik};

const SOURCE_ID: i64 = 7_147_911_467_408_083_127;
const TYPES: &[&str] = &["Manga", "Manhwa", "Doujinshi", "Artist CG"];

#[must_use]
pub fn create(net: Net, clock: Clock) -> QwikKomik {
    QwikKomik::new(
        QwikConfig {
            id: SOURCE_ID,
            name: "Pornhwa.pro",
            lang: "en",
            default_base_url: "https://pornhwa.pro",
            configurable_base_url: false,
            list_route: "manhwa-list",
            types: TYPES,
            statuses: &[],
            image_proxy: "https://cdn.manhwature.com",
            fixed_type_route: Some("manhwa"),
        },
        net,
        clock,
    )
}
