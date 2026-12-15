use std::path::Path;

use ext_common::api::Descriptor;
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default)]
    pub explicit_id: bool,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub extra_hosts: Vec<String>,
}

const fn first_version() -> i32 {
    1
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_descriptor_parses_and_carries_the_explicit_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                assert!(site.explicit_id, "{}", site.name);
                assert_eq!(site.id, 7, "{}", site.name);
                count += 1;
            }
        }
        assert_eq!(count, 1);
    }

    #[test]
    fn mangachan_carries_the_gradle_config() {
        let mangachan = site("mangachan").unwrap();
        assert_eq!(mangachan.base_url, "https://im.manga-chan.me");
        assert!(mangachan.custom_base_url);
        assert_eq!(mangachan.extra_hosts, vec!["manga-chan.me"]);
    }
}
