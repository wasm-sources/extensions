use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    FilterAinzAds,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors upstream LoneSeal boolean flags"
)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default = "default_manga_url_prefix")]
    pub manga_url_prefix: String,
    #[serde(default = "default_overloaded_genres")]
    pub overloaded_genres: Vec<String>,
    #[serde(default)]
    pub include_chapter_title: bool,
    #[serde(default)]
    pub include_series_tag_filter: bool,
    #[serde(default)]
    pub include_project_only_filter: bool,
    #[serde(default)]
    pub include_orientation_filter: bool,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    #[must_use]
    pub fn resolved_api_url(&self) -> String {
        if let Some(api) = &self.api_url {
            return api.trim_end_matches('/').to_owned();
        }
        let host = url::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(ToOwned::to_owned))
            .unwrap_or_default();
        let root = top_private_domain(&host);
        format!("https://api.{root}/api")
    }
}

fn top_private_domain(host: &str) -> &str {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() <= 2 {
        return host;
    }
    let [.., penultimate, last] = parts.as_slice() else {
        return host;
    };
    let last2 = format!("{penultimate}.{last}");
    let two_level_tlds = ["my.id", "co.id", "web.id", "or.id", "co.uk", "com.br"];
    let keep = if two_level_tlds.contains(&last2.as_str()) {
        3
    } else {
        2
    };
    if parts.len() <= keep {
        return host;
    }
    let skip = parts.len() - keep;
    let mut idx = 0;
    for part in parts.iter().take(skip) {
        idx += part.len() + 1;
    }
    &host[idx..]
}

const fn first_version() -> i32 {
    1
}

fn default_manga_url_prefix() -> String {
    "/comic/".to_owned()
}

fn default_overloaded_genres() -> Vec<String> {
    ["action", "adult", "drama", "fantasy", "romance", "smut"]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect()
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
        assert_eq!(source_id("Roseveil", "id", 2), 5_328_028_029_485_519_937);
        assert_eq!(source_id("Soul Scans", "id", 1), 8_061_354_444_776_372_735);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                if site.name == "Ainz Scans" {
                    assert_eq!(site.id, 6_828_652_413_569_586_396);
                } else {
                    assert_eq!(
                        site.id,
                        source_id(&site.name, &site.lang, site.version_id),
                        "{}",
                        site.name
                    );
                }
                count += 1;
            }
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn resolves_api_urls_across_domains() {
        assert_eq!(
            site("ainzscansid").unwrap().resolved_api_url(),
            "https://v1.ainzscans.uk/api"
        );
        assert_eq!(
            site("roseveil").unwrap().resolved_api_url(),
            "https://api.roseveil.my.id/api"
        );
        assert_eq!(
            site("soulscans").unwrap().resolved_api_url(),
            "https://s2.soulscans.fit/api"
        );
    }
}
