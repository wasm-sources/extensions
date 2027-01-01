use std::collections::BTreeMap;

use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

use crate::description::build_description;

pub(crate) const UNKNOWN: &str = "Tidak Diketahui";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 3;

#[derive(Deserialize)]
pub(crate) struct TermsResult {
    pub terms: Vec<Term>,
}

#[derive(Deserialize)]
pub(crate) struct Term {
    pub slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaxonomyMangas {
    pub manga_list: Vec<MangaItem>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pagination {
    pub page: i32,
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaItem {
    pub title: String,
    pub slug: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub status: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub chapters: Vec<Chapter>,
    #[expect(dead_code, reason = "the original DTO parses it without using it")]
    #[serde(rename = "created_at")]
    pub created_at: String,
    #[serde(rename = "alt_titles")]
    pub alt_titles: Option<String>,
    #[serde(rename = "term_list")]
    pub term_list: Option<String>,
    #[serde(rename = "cover_url")]
    pub cover_url: String,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub id: String,
    #[serde(rename = "chapter_number")]
    pub number: f64,
    #[serde(rename = "created_at")]
    pub created_at: String,
    #[expect(dead_code, reason = "the original DTO parses it without using it")]
    pub title: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PageList {
    #[serde(rename = "content_urls")]
    pub pages: Vec<String>,
    #[serde(rename = "manga_slug")]
    pub manga_slug: Option<String>,
}

impl MangaItem {
    pub(crate) fn is_completed(&self) -> bool {
        matches!(
            self.status.to_lowercase().as_str(),
            "completed" | "finished"
        )
    }

    pub(crate) fn term_map(&self) -> BTreeMap<String, Vec<String>> {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let Some(term_list) = self.term_list.as_deref() else {
            return map;
        };
        for entry in term_list.split('|') {
            let parts: Vec<&str> = entry.split(':').collect();
            if let [value, key, _] = parts.as_slice() {
                map.entry((*key).to_owned())
                    .or_default()
                    .push((*value).to_owned());
            }
        }
        map
    }

    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let term_map = self.term_map();
        let is_manhwa = self.kind.eq_ignore_ascii_case("manhwa")
            || term_map
                .get("series")
                .is_some_and(|v| v.iter().any(|s| s.eq_ignore_ascii_case("manhwa")));
        let author = self
            .author
            .as_deref()
            .filter(|author| !author.trim().is_empty() && !author.eq_ignore_ascii_case("N/A"))
            .map(str::to_owned)
            .or_else(|| {
                ["author", "artist", "author_artist", "creator"]
                    .into_iter()
                    .find_map(|key| or_null(term_map.get(key)))
            })
            .or_else(|| or_null(term_map.get("group")));
        let status = match self.status.to_lowercase().as_str() {
            "ongoing" | "publishing" => ONGOING,
            "hiatus" => ON_HIATUS,
            _ if self.is_completed() => COMPLETED,
            _ => 0,
        };
        let genre = term_map.get("genre").map(|genres| {
            let mut sorted = genres.clone();
            sorted.sort_by_key(|genre| genre.to_lowercase());
            sorted
                .iter()
                .map(|genre| title_case(genre))
                .collect::<Vec<_>>()
                .join(", ")
        });
        SManga {
            url: format!("/manga/{}/", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(if self.cover_url.starts_with('/') {
                format!("{base_url}{}", self.cover_url)
            } else {
                self.cover_url.clone()
            }),
            author,
            alt_titles: self
                .alt_titles
                .iter()
                .flat_map(|v| v.split(['|', ',']))
                .map(str::to_owned)
                .collect(),
            original_language: ext_common::metadata::comic_type_language(&self.kind)
                .map(str::to_owned),
            extra_info: [
                (
                    "Group",
                    (!is_manhwa)
                        .then(|| or_null(term_map.get("group")))
                        .flatten(),
                ),
                (
                    "Karakter",
                    (!is_manhwa)
                        .then(|| or_null(term_map.get("character")))
                        .flatten(),
                ),
                ("Seri", term_map.get("series").map(|v| v.join(", "))),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            description: Some(build_description(self, &term_map)),
            genre,
            status,
            ..SManga::default()
        }
    }
}

impl Chapter {
    pub(crate) fn to_schapter(&self, is_last: bool) -> SChapter {
        let number = format_number(self.number);
        SChapter {
            url: self.id.clone(),
            name: format!("Chapter {number}{}", if is_last { " END" } else { "" }),
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "Only the legacy chapter_number field requires f32"
            )]
            chapter_number: self.number as f32,
            date_upload: crate::parse_instant(&self.created_at),
            ..SChapter::default()
        }
    }
}

fn format_number(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn title_case(value: &str) -> String {
    let lowered = value.to_lowercase();
    crate::description::split_whitespace(&lowered)
        .into_iter()
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn cleaned(names: &[String]) -> Option<Vec<String>> {
    let kept: Vec<String> = names
        .iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("N/A"))
        .collect();
    (!kept.is_empty()).then_some(kept)
}

pub(crate) fn or_unknown(names: Option<&Vec<String>>) -> String {
    names
        .and_then(|names| cleaned(names))
        .map_or_else(|| UNKNOWN.to_owned(), |names| names.join(", "))
}

pub(crate) fn or_null(names: Option<&Vec<String>>) -> Option<String> {
    names
        .and_then(|names| cleaned(names))
        .map(|names| names.join(", "))
}
