use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    KeepSingularMangaUrl,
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
    pub api_url: String,
    pub cdn_api_url: String,
    pub cdn_url: String,
    pub scan_id: String,
    #[serde(default = "default_genre_id")]
    pub default_genre_id: String,
    #[serde(default = "default_limit_per_page")]
    pub limit_per_page: String,
    #[serde(default = "default_supports_filters")]
    pub supports_filters: bool,
    #[serde(default = "default_formats")]
    pub formats_list: Vec<(String, String)>,
    #[serde(default = "default_status")]
    pub status_list: Vec<(String, String)>,
    #[serde(default = "default_orders")]
    pub orders_list: Vec<(String, String)>,
    #[serde(default)]
    pub genres_list: Vec<(String, String)>,
    #[serde(default)]
    pub tags_list: Vec<(String, String)>,
    #[serde(default)]
    pub email_preference_key: Option<String>,
    #[serde(default)]
    pub password_preference_key: Option<String>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    #[must_use]
    pub fn email_pref_key(&self) -> String {
        self.email_preference_key
            .clone()
            .unwrap_or_else(|| format!("email_{}", self.id))
    }

    #[must_use]
    pub fn password_pref_key(&self) -> String {
        self.password_preference_key
            .clone()
            .unwrap_or_else(|| format!("password_{}", self.id))
    }
}

const fn first_version() -> i32 {
    1
}

fn default_genre_id() -> String {
    "1".to_owned()
}

fn default_limit_per_page() -> String {
    "26".to_owned()
}

const fn default_supports_filters() -> bool {
    true
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
        .collect()
}

fn default_formats() -> Vec<(String, String)> {
    pairs(&[
        ("Todos", ""),
        ("Mangá", "3"),
        ("Manhua", "2"),
        ("Manhwa", "1"),
    ])
}

fn default_status() -> Vec<(String, String)> {
    pairs(&[
        ("Todos", ""),
        ("Cancelado", "4"),
        ("Concluído", "2"),
        ("Em Andamento", "1"),
        ("Hiato", "3"),
    ])
}

fn default_orders() -> Vec<(String, String)> {
    pairs(&[
        ("Última atualização", "ultima_atualizacao"),
        ("Lançamentos", "criacao"),
        ("Mais Visualizadas", "visualizacoes_geral"),
        ("Melhor avaliação", "rating"),
        ("A-Z", "nome"),
    ])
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

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(
            source_id("Vegitoons", "pt-BR", 1),
            7_104_462_396_017_692_362
        );
        assert_eq!(
            source_id("Maid Scan", "pt-BR", 1),
            7_624_757_094_973_334_315
        );
        assert_eq!(source_id("Verdinha", "pt-BR", 1), 3_410_911_112_857_734_134);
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
        assert_eq!(count, 3);
    }

    #[test]
    fn descriptors_carry_the_site_overrides() {
        let maidscan = site("maidscan").unwrap();
        assert_eq!(maidscan.scan_id, "3");
        assert_eq!(maidscan.default_genre_id, "4");
        assert_eq!(maidscan.formats_list.len(), 3);
        assert_eq!(maidscan.status_list.len(), 5);
        assert!(!maidscan.has_quirk(Quirk::KeepSingularMangaUrl));

        let vegitoons = site("vegitoons").unwrap();
        assert_eq!(vegitoons.scan_id, "1");
        assert_eq!(vegitoons.default_genre_id, "1");
        assert!(vegitoons.has_quirk(Quirk::KeepSingularMangaUrl));

        let verdinha = site("verdinha").unwrap();
        assert_eq!(verdinha.scan_id, "1");
        assert_eq!(verdinha.api_url, "https://api.verdinha.wtf");
        assert!(!verdinha.has_quirk(Quirk::KeepSingularMangaUrl));
    }
}
