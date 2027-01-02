mod dto;
mod qwik;

#[cfg(target_arch = "wasm32")]
mod wasm;

use ext_common::Net;

use crate::qwik::QwikConfig;
pub use crate::qwik::{Clock, QwikKomik};

const SOURCE_ID: i64 = 7_155_209_849_044_098_012;
const TYPES: &[&str] = &[
    "Manga",
    "Manhwa",
    "Manhua",
    "Doujinshi",
    "Eroge",
    "Webtoon",
    "Comic",
];
const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "status/on-going"),
    ("Completed", "status/end"),
    ("Hiatus", "status/hiatus"),
    ("Upcoming", "status/upcoming"),
    ("Cancelled", "status/canceled"),
];

#[must_use]
pub fn create(net: Net, clock: Clock) -> QwikKomik {
    QwikKomik::new(
        QwikConfig {
            id: SOURCE_ID,
            name: "YuKomik",
            lang: "id",
            default_base_url: "https://v1.yukomik.com",
            configurable_base_url: true,
            list_route: "comic-list",
            types: TYPES,
            statuses: STATUSES,
            image_proxy: "https://cdn.imgkomik.xyz",
            fixed_type_route: None,
        },
        net,
        clock,
    )
}
