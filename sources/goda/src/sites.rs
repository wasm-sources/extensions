use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    MigrateOn404,
    RemovedMangaError,
    MgsearcherApi,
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
    #[serde(default = "default_true")]
    pub enable_genres: bool,
    #[serde(default)]
    pub mirrors: Vec<String>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }
}

const fn first_version() -> i32 {
    1
}

const fn default_true() -> bool {
    true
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
    let bytes = [
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ];
    i64::from_be_bytes(bytes) & i64::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPLICIT_IDS: &[(&str, i64)] = &[("baozimhorg", 774_030_471_139_699_415)];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Goda", "en", 1), 4_273_874_799_952_447_458);
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_expected_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            let descriptor = descriptor(&path).unwrap();
            for site in descriptor.sites {
                if let Some((_, explicit)) = EXPLICIT_IDS.iter().find(|(s, _)| *s == stem) {
                    assert_eq!(site.id, *explicit, "{stem}");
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
        assert_eq!(count, 3);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let goda = site("goda").unwrap();
        assert_eq!(goda.id, 4_273_874_799_952_447_458);
        assert_eq!(goda.base_url, "https://manhuascans.org");
        assert!(goda.enable_genres);
        assert_eq!(goda.mirrors, Vec::<String>::new());
        assert_eq!(goda.quirks, Vec::<Quirk>::new());

        let baozimh = site("baozimhorg").unwrap();
        assert_eq!(baozimh.id, 774_030_471_139_699_415);
        assert_eq!(baozimh.name, "GoDa漫画");
        assert_eq!(baozimh.mirrors.len(), 6);
        assert!(baozimh.has_quirk(Quirk::MigrateOn404));
        assert!(baozimh.has_quirk(Quirk::RemovedMangaError));
        assert!(baozimh.has_quirk(Quirk::MgsearcherApi));

        let eighteen = site("eighteenmanhua").unwrap();
        assert_eq!(eighteen.name, "18漫画");
        assert_eq!(eighteen.base_url, "https://18mh.org");
        assert_eq!(eighteen.quirks, Vec::<Quirk>::new());
    }
}
