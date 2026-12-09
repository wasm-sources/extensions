use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FilterOption {
    pub name: String,
    pub value: String,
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
    pub encryption_key: String,
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default)]
    pub cdn_url: Option<String>,
    #[serde(default = "default_web_manga_path_segment")]
    pub web_manga_path_segment: String,
    #[serde(default = "default_web_chapter_path_segment")]
    pub web_chapter_path_segment: String,
    #[serde(default)]
    pub web_url_salt: Option<String>,
    #[serde(default = "default_web_url_window_millis")]
    pub web_url_window_millis: i64,
    #[serde(default)]
    pub requires_login: bool,
    #[serde(default = "default_latest_page_size")]
    pub latest_page_size: i32,
    #[serde(default = "default_search_page_size")]
    pub search_page_size: i32,
    #[serde(default = "default_email_preference_key")]
    pub email_preference_key: String,
    #[serde(default = "default_password_preference_key")]
    pub password_preference_key: String,
    #[serde(default = "default_token_preference_key")]
    pub token_preference_key: String,
    #[serde(default = "default_login_required_message")]
    pub login_required_message: String,
    #[serde(default = "default_login_warning_message")]
    pub login_warning_message: String,
    #[serde(default = "default_login_dialog_message_format")]
    pub login_dialog_message_format: String,
    #[serde(default = "default_email_preference_title")]
    pub email_preference_title: String,
    #[serde(default = "default_email_preference_summary")]
    pub email_preference_summary: String,
    #[serde(default = "default_password_preference_title")]
    pub password_preference_title: String,
    #[serde(default = "default_password_preference_summary")]
    pub password_preference_summary: String,
    #[serde(default)]
    pub status_options: Vec<FilterOption>,
    #[serde(default)]
    pub format_options: Vec<FilterOption>,
    #[serde(default)]
    pub tag_options: Vec<FilterOption>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    CompactTimedWebMangaReference,
    BritanniaEnvApiToken,
}

const fn first_version() -> i32 {
    1
}

fn default_web_manga_path_segment() -> String {
    "obra".to_owned()
}

fn default_web_chapter_path_segment() -> String {
    "capitulo".to_owned()
}

const fn default_web_url_window_millis() -> i64 {
    7_200_000
}

const fn default_latest_page_size() -> i32 {
    24
}

const fn default_search_page_size() -> i32 {
    20
}

fn default_email_preference_key() -> String {
    "pref_email".to_owned()
}

fn default_password_preference_key() -> String {
    "pref_password".to_owned()
}

fn default_token_preference_key() -> String {
    "pref_token".to_owned()
}

fn default_login_required_message() -> String {
    "Faça o login nas configurações".to_owned()
}

fn default_login_warning_message() -> String {
    "⚠️ Os dados inseridos nesta seção serão usados somente para realizar o login na fonte."
        .to_owned()
}

fn default_login_dialog_message_format() -> String {
    "Insira %s para prosseguir com o acesso aos recursos disponíveis na fonte.".to_owned()
}

fn default_email_preference_title() -> String {
    "E-mail".to_owned()
}

fn default_email_preference_summary() -> String {
    "E-mail de acesso".to_owned()
}

fn default_password_preference_title() -> String {
    "Senha".to_owned()
}

fn default_password_preference_summary() -> String {
    "Senha de acesso".to_owned()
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

    const EXPLICIT_IDS: &[(&str, i64)] = &[("imperiodabritannia", 7_355_004_027_880_350_247)];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(
            source_id("Bladetoons", "pt-BR", 1),
            7_671_549_037_049_858_081
        );
        assert_eq!(
            source_id("Bladetoons", "pt-BR", 1),
            source_id("bladetoons", "pt-BR", 1)
        );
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
                if let Some((_, expected)) = EXPLICIT_IDS.iter().find(|(name, _)| *name == stem) {
                    assert_eq!(site.id, *expected, "{}", site.name);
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
        assert_eq!(count, 2);
    }

    #[test]
    fn descriptors_carry_the_site_config() {
        let blade = site("bladetoons").unwrap();
        assert_eq!(blade.id, 7_671_549_037_049_858_081);
        assert!(blade.requires_login);
        assert_eq!(
            blade.web_url_salt.as_deref(),
            Some("mango-secret-salt-2024")
        );
        assert!(blade.quirks.contains(&Quirk::CompactTimedWebMangaReference));

        let imperio = site("imperiodabritannia").unwrap();
        assert_eq!(imperio.id, 7_355_004_027_880_350_247);
        assert!(!imperio.requires_login);
        assert_eq!(imperio.web_manga_path_segment, "manga");
        assert!(imperio.quirks.contains(&Quirk::BritanniaEnvApiToken));
    }
}
