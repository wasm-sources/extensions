use std::sync::LazyLock;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::date::parse_paris_date;
use crate::markdown::build_description;

static GENRE_COUNT_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\s*\([0-9]+\)$").ok());

pub(crate) fn strip_api_prefix(body: &str) -> &str {
    body.split_once('\n').map_or(body, |(_, rest)| rest)
}

#[derive(Deserialize)]
pub(crate) struct CatalogueDto {
    pub(crate) produits: Vec<CatalogueProductDto>,
    pub(crate) nb: i32,
}

#[derive(Deserialize)]
pub(crate) struct CatalogueProductDto {
    #[serde(rename = "ref")]
    ref_id: i32,
    seo: String,
    titre: String,
    images: ImagesDto,
}

impl CatalogueProductDto {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: format!("{}/{}", self.seo, self.ref_id),
            title: Some(self.titre),
            thumbnail_url: self.images.thumbnail(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct FiltersDto {
    pub(crate) genres: Vec<GenreDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct GenreDto {
    #[serde(rename = "id_genre")]
    pub(crate) id: i32,
    #[serde(rename = "genre")]
    label: String,
}

impl GenreDto {
    pub(crate) fn name(&self) -> String {
        GENRE_COUNT_REGEX.as_ref().map_or_else(
            || self.label.clone(),
            |re| re.replace(&self.label, "").into_owned(),
        )
    }
}

#[derive(Deserialize)]
pub(crate) struct ImagesDto {
    #[serde(rename = "img_grande")]
    large: Vec<String>,
    #[serde(rename = "img_mobile_400")]
    small: Vec<String>,
}

impl ImagesDto {
    fn cover(&self) -> Option<String> {
        self.large.first().cloned()
    }

    fn thumbnail(&self) -> Option<String> {
        self.small.first().cloned()
    }
}

#[derive(Deserialize)]
pub(crate) struct ProductDto {
    #[serde(default)]
    pub(crate) produit: Option<ProductDetailsDto>,
    #[serde(default)]
    pub(crate) message: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ProductDetailsDto {
    #[serde(rename = "ref")]
    ref_id: i32,
    seo: String,
    titre: String,
    #[serde(rename = "titre_licence_vo", default)]
    original_title: Option<String>,
    #[serde(rename = "type_licence", default)]
    license_type: Option<String>,
    #[serde(default)]
    age: Option<String>,
    #[serde(rename = "date_parution", default)]
    release_date: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    manga: Option<CreditsDto>,
    genres: Vec<GenreDto>,
    images: ImagesDto,
    extraits: Vec<ExtractDto>,
}

impl ProductDetailsDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let genre = self
            .genres
            .iter()
            .map(GenreDto::name)
            .collect::<Vec<_>>()
            .join(", ");
        let update_strategy = if self.extraits.is_empty() {
            UpdateStrategy::AlwaysUpdate
        } else {
            UpdateStrategy::OnlyFetchOnce
        };
        SManga {
            url: format!("{}/{}", self.seo, self.ref_id),
            title: Some(self.titre.clone()),
            author: self.manga.as_ref().and_then(CreditsDto::authors),
            artist: self.manga.as_ref().and_then(CreditsDto::artist),
            description: build_description(
                &[self.license_type.as_deref(), self.age.as_deref()],
                self.description.as_deref(),
                self.original_title.as_deref(),
            ),
            genre: (!genre.is_empty()).then_some(genre),
            thumbnail_url: self.images.cover(),
            update_strategy,
            initialized: true,
            alt_titles: self
                .original_title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case(self.titre.trim()))
                .map(str::to_owned)
                .into_iter()
                .collect(),
            ..SManga::default()
        }
    }

    pub(crate) fn to_chapters(&self) -> Vec<SChapter> {
        if self.extraits.is_empty() {
            return Vec::new();
        }
        let pages: Vec<Value> = self
            .extraits
            .iter()
            .map(|extract| Value::String(extract.full.clone()))
            .collect();
        let mut memo = Map::new();
        memo.insert("pages".to_owned(), Value::Array(pages));
        vec![SChapter {
            url: self.ref_id.to_string(),
            name: "Extrait".to_owned(),
            date_upload: parse_paris_date(self.release_date.as_deref()),
            memo,
            ..SChapter::default()
        }]
    }
}

#[derive(Deserialize)]
pub(crate) struct CreditsDto {
    #[serde(default)]
    auteur: Option<String>,
    #[serde(default)]
    scenariste: Option<String>,
    #[serde(default)]
    illustrateur: Option<String>,
}

impl CreditsDto {
    fn authors(&self) -> Option<String> {
        let mut names = Vec::new();
        for name in [self.auteur.as_deref(), self.scenariste.as_deref()]
            .into_iter()
            .flatten()
            .filter(|name| !name.trim().is_empty())
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        (!names.is_empty()).then(|| names.join(", "))
    }

    fn artist(&self) -> Option<String> {
        self.illustrateur
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned)
    }
}

#[derive(Deserialize)]
pub(crate) struct ExtractDto {
    full: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_json_hijacking_prefix_line() {
        assert_eq!(strip_api_prefix(")]}',\n{\"ok\":true}"), "{\"ok\":true}");
        assert_eq!(strip_api_prefix("{\"ok\":true}"), "{\"ok\":true}");
    }

    #[test]
    fn strips_trailing_count_from_genre_label() {
        let genre = GenreDto {
            id: 2,
            label: "Action (247)".to_owned(),
        };
        assert_eq!(genre.name(), "Action");

        let plain = GenreDto {
            id: 1,
            label: "Comédie".to_owned(),
        };
        assert_eq!(plain.name(), "Comédie");
    }

    #[test]
    fn deduplicates_authors_and_drops_blank_credits() {
        let same = CreditsDto {
            auteur: Some("Alp".to_owned()),
            scenariste: Some("Alp".to_owned()),
            illustrateur: Some("Alp".to_owned()),
        };
        assert_eq!(same.authors().as_deref(), Some("Alp"));
        assert_eq!(same.artist().as_deref(), Some("Alp"));

        let distinct = CreditsDto {
            auteur: Some("A".to_owned()),
            scenariste: Some("B".to_owned()),
            illustrateur: Some("   ".to_owned()),
        };
        assert_eq!(distinct.authors().as_deref(), Some("A, B"));
        assert_eq!(distinct.artist(), None);
    }
}
