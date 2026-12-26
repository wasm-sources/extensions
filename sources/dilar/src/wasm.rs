use super::Dilar;
use ext_common::{
    Net,
    api::{
        Http,
        guest::{Header, Sources},
    },
};
use std::sync::Arc;

fn build(http: Arc<dyn Http>) -> Sources {
    vec![Box::new(Dilar::new(Net::Host(http)))]
}

ext_common::api::export_extension!(
    Header {
        pkg: "eu.kanade.tachiyomi.extension.ar.dilar",
        name: "Dilar",
        lang: "ar",
        version_code: 106_025,
        content_warning: 0,
    },
    build
);
