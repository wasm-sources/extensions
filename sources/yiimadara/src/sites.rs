use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    Manga18fxBrowse,
    DirectoryPageSegment,
    RateLimitSameHost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RawEntries {
    Show,
    Hide,
    Only,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default = "default_manga_path")]
    pub manga_path: String,
    #[serde(default = "default_directory_path")]
    pub directory_path: Option<String>,
    #[serde(default)]
    pub page_segment: bool,
    #[serde(default)]
    pub trailing_slash: bool,
    #[serde(default = "default_search_param")]
    pub search_param: String,
    #[serde(default = "default_completed_path")]
    pub completed_path: Option<String>,
    #[serde(default)]
    pub raw_path: Option<String>,
    #[serde(default)]
    pub raw_entries: Option<RawEntries>,
    #[serde(default = "default_true")]
    pub supports_filter_fetching: bool,
    #[serde(default)]
    pub static_genres: Vec<(String, String)>,
    #[serde(default)]
    pub sort_options: Vec<(String, String)>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    #[must_use]
    pub fn resolved_raw_entries(&self) -> RawEntries {
        if let Some(r) = self.raw_entries {
            return r;
        }
        match self.lang.as_str() {
            "en" => RawEntries::Hide,
            "ko" => RawEntries::Only,
            _ => RawEntries::Show,
        }
    }
}

const fn first_version() -> i32 {
    1
}

const fn default_true() -> bool {
    true
}

fn default_manga_path() -> String {
    "manga".to_owned()
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "Serde requires the default to match the optional field type"
)]
fn default_directory_path() -> Option<String> {
    Some("manga".to_owned())
}

fn default_search_param() -> String {
    "q".to_owned()
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "Serde requires the default to match the optional field type"
)]
fn default_completed_path() -> Option<String> {
    Some("completed".to_owned())
}

pub fn descriptor(path: &Path) -> Result<Descriptor<Site>, String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn site(stem: &str) -> Result<Site, String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("sites")
        .join(format!("{stem}.json"));
    descriptor(&path)?
        .sites
        .into_iter()
        .next()
        .ok_or_else(|| format!("{stem} has no site"))
}

#[must_use]
pub fn source_id(name: &str, lang: &str, version_id: i32) -> i64 {
    let key = format!("{}/{lang}/{version_id}", name.to_lowercase());
    let digest = Md5::digest(key.as_bytes());
    let mut bytes = [0; 8];
    for (dest, byte) in bytes.iter_mut().zip(digest) {
        *dest = byte;
    }
    i64::from_be_bytes(bytes) & i64::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("ReadManga18", "en", 1), 8_341_261_297_497_729_714);
        assert_eq!(source_id("Manhwa18.cc", "en", 1), 4_841_602_236_575_491_202);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                if !(site.name == "Manga18fx" && site.lang == "en") {
                    assert_eq!(
                        site.id,
                        source_id(&site.name, &site.lang, site.version_id),
                        "{} ({})",
                        site.name,
                        site.lang
                    );
                }
                count += 1;
            }
        }
        assert_eq!(count, 12);
    }
}
