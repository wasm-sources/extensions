use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ViewerDoc {
    #[serde(rename = "Location")]
    pub location: Location,
    #[serde(rename = "Orders")]
    pub orders: Vec<Order>,
}

#[derive(Deserialize)]
pub(crate) struct Location {
    pub base: String,
    #[serde(rename = "scramble_dir")]
    pub scramble_dir: String,
}

#[derive(Deserialize)]
pub(crate) struct Order {
    pub no: i32,
    pub name: String,
    pub scramble: Scramble,
}

#[derive(Deserialize)]
pub(crate) struct Scramble {
    w: i32,
    h: i32,
    crops: Vec<Crop>,
}

impl Scramble {
    pub(crate) fn encode(&self) -> String {
        let mut out = format!("{},{}", self.w, self.h);
        for crop in &self.crops {
            let _formatted = write!(
                out,
                ";{},{},{},{},{},{}",
                crop.x, crop.y, crop.x2, crop.y2, crop.w, crop.h
            );
        }
        out
    }
}

#[derive(Deserialize)]
pub(crate) struct Crop {
    pub x: i32,
    pub y: i32,
    pub x2: i32,
    pub y2: i32,
    pub w: i32,
    pub h: i32,
}

pub(crate) fn decode_document(encoded: &str) -> Option<ViewerDoc> {
    let bytes = STANDARD.decode(encoded.trim()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scramble_descriptors_are_encoded_like_the_site() {
        let scramble = Scramble {
            w: 827,
            h: 1170,
            crops: vec![
                Crop {
                    x: 621,
                    y: 586,
                    x2: 0,
                    y2: 0,
                    w: 206,
                    h: 293,
                },
                Crop {
                    x: 0,
                    y: 586,
                    x2: 206,
                    y2: 0,
                    w: 207,
                    h: 293,
                },
            ],
        };
        assert_eq!(
            scramble.encode(),
            "827,1170;621,586,0,0,206,293;0,586,206,0,207,293"
        );
    }

    #[test]
    fn empty_scramble_has_only_the_page_size() {
        let scramble = Scramble {
            w: 640,
            h: 960,
            crops: Vec::new(),
        };
        assert_eq!(scramble.encode(), "640,960");
    }
}
