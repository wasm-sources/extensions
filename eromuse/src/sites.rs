use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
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
    #[serde(default = "default_albums")]
    pub albums: Vec<Album>,
    #[serde(default = "default_sorts")]
    pub sorts: Vec<Sort>,
    #[serde(default = "album_selector")]
    pub album_selector: String,
    #[serde(default = "top_level_path_segment")]
    pub top_level_path_segment: String,
    #[serde(default = "popular_url")]
    pub popular_url: String,
    #[serde(default)]
    pub popular_sort: String,
    #[serde(default = "latest_url")]
    pub latest_url: String,
    #[serde(default = "latest_sort")]
    pub latest_sort: String,
    #[serde(default = "linked_chapter_selector")]
    pub linked_chapter_selector: String,
    #[serde(default = "page_thumbnail_selector")]
    pub page_thumbnail_selector: String,
    #[serde(default = "page_thumbnail_path_segment")]
    pub page_thumbnail_path_segment: String,
    #[serde(default = "page_full_size_path_segment")]
    pub page_full_size_path_segment: String,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Album {
    pub name: String,
    pub path: String,
    pub kind: AlbumKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlbumKind {
    VariousAuthors,
    Author,
    SearchResultsOrBase,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sort {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    ErofusSearch,
    ErofusDetails,
}

const fn first_version() -> i32 {
    1
}

fn album_selector() -> String {
    "a.c-tile:has(img):not(:has(.members-only))".to_owned()
}

fn top_level_path_segment() -> String {
    "porn/album".to_owned()
}

fn popular_url() -> String {
    "/porn/album/Various-Authors".to_owned()
}

fn latest_url() -> String {
    "/porn/album/Various-Authors?sort=date".to_owned()
}

fn latest_sort() -> String {
    "date".to_owned()
}

fn linked_chapter_selector() -> String {
    "a.c-tile:has(img)[href*=/porn/album/]".to_owned()
}

fn page_thumbnail_selector() -> String {
    "a.c-tile:has(img)[href*=/porn/picture/] img".to_owned()
}

fn page_thumbnail_path_segment() -> String {
    "/th/".to_owned()
}

fn page_full_size_path_segment() -> String {
    "/fl/".to_owned()
}

fn default_albums() -> Vec<Album> {
    THEME_ALBUMS
        .iter()
        .map(|(name, path, kind)| Album {
            name: (*name).to_owned(),
            path: (*path).to_owned(),
            kind: *kind,
        })
        .collect()
}

fn default_sorts() -> Vec<Sort> {
    THEME_SORTS
        .iter()
        .map(|(name, value)| Sort {
            name: (*name).to_owned(),
            value: (*value).to_owned(),
        })
        .collect()
}

const THEME_SORTS: &[(&str, &str)] = &[
    ("Views", ""),
    ("Likes", "like"),
    ("Date", "date"),
    ("A-Z", "az"),
];

const THEME_ALBUMS: &[(&str, &str, AlbumKind)] = &[
    ("All Authors", "", AlbumKind::SearchResultsOrBase),
    (
        "Various Authors",
        "album/Various-Authors",
        AlbumKind::VariousAuthors,
    ),
    (
        "Fakku Comics",
        "album/Fakku-Comics",
        AlbumKind::VariousAuthors,
    ),
    (
        "Hentai and Manga English",
        "album/Hentai-and-Manga-English",
        AlbumKind::VariousAuthors,
    ),
    (
        "Fake Celebrities Sex Pictures",
        "album/Fake-Celebrities-Sex-Pictures",
        AlbumKind::Author,
    ),
    (
        "MilfToon Comics",
        "album/MilfToon-Comics",
        AlbumKind::Author,
    ),
    (
        "BE Story Club Comics",
        "album/BE-Story-Club-Comics",
        AlbumKind::Author,
    ),
    (
        "ShadBase Comics",
        "album/ShadBase-Comics",
        AlbumKind::Author,
    ),
    ("ZZZ Comics", "album/ZZZ-Comics", AlbumKind::Author),
    (
        "PalComix Comics",
        "album/PalComix-Comics",
        AlbumKind::Author,
    ),
    ("MCC Comics", "album/MCC-Comics", AlbumKind::Author),
    (
        "Expansionfan Comics",
        "album/Expansionfan-Comics",
        AlbumKind::Author,
    ),
    ("JAB Comics", "album/JAB-Comics", AlbumKind::Author),
    (
        "Giantess Fan Comics",
        "album/Giantess-Fan-Comics",
        AlbumKind::Author,
    ),
    (
        "Renderotica Comics",
        "album/Renderotica-Comics",
        AlbumKind::Author,
    ),
    (
        "IllustratedInterracial.com Comics",
        "album/IllustratedInterracial_com-Comics",
        AlbumKind::Author,
    ),
    (
        "Giantess Club Comics",
        "album/Giantess-Club-Comics",
        AlbumKind::Author,
    ),
    (
        "Innocent Dickgirls Comics",
        "album/Innocent-Dickgirls-Comics",
        AlbumKind::Author,
    ),
    (
        "Locofuria Comics",
        "album/Locofuria-Comics",
        AlbumKind::Author,
    ),
    (
        "PigKing - CrazyDad Comics",
        "album/PigKing-CrazyDad-Comics",
        AlbumKind::Author,
    ),
    (
        "Cartoon Reality Comics",
        "album/Cartoon-Reality-Comics",
        AlbumKind::Author,
    ),
    (
        "Affect3D Comics",
        "album/Affect3D-Comics",
        AlbumKind::Author,
    ),
    ("TG Comics", "album/TG-Comics", AlbumKind::Author),
    (
        "Melkormancin.com Comics",
        "album/Melkormancin_com-Comics",
        AlbumKind::Author,
    ),
    (
        "Seiren.com.br Comics",
        "album/Seiren_com_br-Comics",
        AlbumKind::Author,
    ),
    (
        "Tracy Scops Comics",
        "album/Tracy-Scops-Comics",
        AlbumKind::Author,
    ),
    (
        "Fred Perry Comics",
        "album/Fred-Perry-Comics",
        AlbumKind::Author,
    ),
    (
        "Witchking00 Comics",
        "album/Witchking00-Comics",
        AlbumKind::Author,
    ),
    ("8muses Comics", "album/8muses-Comics", AlbumKind::Author),
    ("KAOS Comics", "album/KAOS-Comics", AlbumKind::Author),
    ("Vaesark Comics", "album/Vaesark-Comics", AlbumKind::Author),
    (
        "Fansadox Comics",
        "album/Fansadox-Comics",
        AlbumKind::Author,
    ),
    (
        "DreamTales Comics",
        "album/DreamTales-Comics",
        AlbumKind::Author,
    ),
    ("Croc Comics", "album/Croc-Comics", AlbumKind::Author),
    (
        "Jay Marvel Comics",
        "album/Jay-Marvel-Comics",
        AlbumKind::Author,
    ),
    (
        "JohnPersons.com Comics",
        "album/JohnPersons_com-Comics",
        AlbumKind::Author,
    ),
    (
        "MuscleFan Comics",
        "album/MuscleFan-Comics",
        AlbumKind::Author,
    ),
    (
        "Taboolicious.xxx Comics",
        "album/Taboolicious_xxx-Comics",
        AlbumKind::Author,
    ),
    (
        "MongoBongo Comics",
        "album/MongoBongo-Comics",
        AlbumKind::Author,
    ),
    (
        "Slipshine Comics",
        "album/Slipshine-Comics",
        AlbumKind::Author,
    ),
    (
        "Everfire Comics",
        "album/Everfire-Comics",
        AlbumKind::Author,
    ),
    (
        "PrismGirls Comics",
        "album/PrismGirls-Comics",
        AlbumKind::Author,
    ),
    (
        "Abimboleb Comics",
        "album/Abimboleb-Comics",
        AlbumKind::Author,
    ),
    (
        "Y3DF - Your3DFantasy.com Comics",
        "album/Y3DF-Your3DFantasy_com-Comics",
        AlbumKind::Author,
    ),
    ("Grow Comics", "album/Grow-Comics", AlbumKind::Author),
    (
        "OkayOkayOKOk Comics",
        "album/OkayOkayOKOk-Comics",
        AlbumKind::Author,
    ),
    ("Tufos Comics", "album/Tufos-Comics", AlbumKind::Author),
    ("Cartoon Valley", "album/Cartoon-Valley", AlbumKind::Author),
    (
        "3DMonsterStories.com Comics",
        "album/3DMonsterStories_com-Comics",
        AlbumKind::Author,
    ),
    (
        "Kogeikun Comics",
        "album/Kogeikun-Comics",
        AlbumKind::Author,
    ),
    (
        "The Foxxx Comics",
        "album/The-Foxxx-Comics",
        AlbumKind::Author,
    ),
    (
        "Theme Collections",
        "album/Theme-Collections",
        AlbumKind::Author,
    ),
    (
        "Interracial-Comics",
        "album/Interracial-Comics",
        AlbumKind::Author,
    ),
    (
        "Expansion Comics",
        "album/Expansion-Comics",
        AlbumKind::Author,
    ),
    ("Moiarte Comics", "album/Moiarte-Comics", AlbumKind::Author),
    (
        "Incognitymous Comics",
        "album/Incognitymous-Comics",
        AlbumKind::Author,
    ),
    (
        "DizzyDills Comics",
        "album/DizzyDills-Comics",
        AlbumKind::Author,
    ),
    (
        "DukesHardcoreHoneys.com Comics",
        "album/DukesHardcoreHoneys_com-Comics",
        AlbumKind::Author,
    ),
    (
        "Stormfeder Comics",
        "album/Stormfeder-Comics",
        AlbumKind::Author,
    ),
    (
        "Bimbo Story Club Comics",
        "album/Bimbo-Story-Club-Comics",
        AlbumKind::Author,
    ),
    ("Smudge Comics", "album/Smudge-Comics", AlbumKind::Author),
    (
        "Dollproject Comics",
        "album/Dollproject-Comics",
        AlbumKind::Author,
    ),
    (
        "SuperHeroineComixxx",
        "album/SuperHeroineComixxx",
        AlbumKind::Author,
    ),
    (
        "Karmagik Comics",
        "album/Karmagik-Comics",
        AlbumKind::Author,
    ),
    (
        "Blacknwhite.com Comics",
        "album/Blacknwhite_com-Comics",
        AlbumKind::Author,
    ),
    (
        "ArtOfJaguar Comics",
        "album/ArtOfJaguar-Comics",
        AlbumKind::Author,
    ),
    (
        "Kirtu.com Comics",
        "album/Kirtu_com-Comics",
        AlbumKind::Author,
    ),
    (
        "UberMonkey Comics",
        "album/UberMonkey-Comics",
        AlbumKind::Author,
    ),
    (
        "DarkSoul3D Comics",
        "album/DarkSoul3D-Comics",
        AlbumKind::Author,
    ),
    (
        "Markydaysaid Comics",
        "album/Markydaysaid-Comics",
        AlbumKind::Author,
    ),
    ("Central Comics", "album/Central-Comics", AlbumKind::Author),
    (
        "Frozen Parody Comics",
        "album/Frozen-Parody-Comics",
        AlbumKind::Author,
    ),
    (
        "Blacknwhitecomics.com Comix",
        "album/Blacknwhitecomics_com-Comix",
        AlbumKind::Author,
    ),
];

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

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
        assert_eq!(source_id("8Muses", "en", 1), 1_802_675_169_972_965_535);
        assert_eq!(source_id("erofus", "en", 1), source_id("Erofus", "en", 1));
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                assert_eq!(
                    site.id,
                    source_id(&site.name, &site.lang, site.version_id),
                    "{}",
                    site.name
                );
                count += 1;
            }
        }
        assert_eq!(count, 2);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let eightmuses = site("eightmuses").unwrap();
        assert_eq!(eightmuses.base_url, "https://comics.8muses.com");
        assert_eq!(eightmuses.albums.len(), 73);
        assert_eq!(eightmuses.sorts.len(), 4);
        assert_eq!(
            eightmuses.album_selector,
            "a.c-tile:has(img):not(:has(.members-only))"
        );
        assert_eq!(eightmuses.quirks, Vec::new());
        let erofus = site("erofus").unwrap();
        assert_eq!(erofus.base_url, "https://www.erofus.com");
        assert_eq!(erofus.albums.len(), 81);
        assert_eq!(erofus.top_level_path_segment, "comics");
        assert_eq!(erofus.popular_sort, "viewed");
        assert_eq!(
            erofus.quirks,
            vec![Quirk::ErofusSearch, Quirk::ErofusDetails]
        );
    }
}
