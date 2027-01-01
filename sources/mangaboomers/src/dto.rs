use ext_common::api::{ExtraInfo, SChapter, SManga};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::parse::{BASE_URL, chapter_date, description_from_html, resolve_url};

pub(crate) const MANGA_ID: &str = "mangaId";

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: i64,
    pub name: String,
    #[serde(default)]
    thumbnail: Option<String>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .thumbnail
                .as_deref()
                .and_then(|thumbnail| resolve_url(BASE_URL, thumbnail)),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SearchDto {
    pub mangas: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaInfoDto {
    id: i64,
    name: String,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(rename = "alternateNames", default)]
    alternate_names: Option<String>,
    #[serde(rename = "originalName", default)]
    original_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(rename = "translateState", default)]
    translate_state: Option<String>,
    #[serde(default)]
    genres: Vec<NameDto>,
}

impl MangaInfoDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let genre = self
            .genres
            .iter()
            .map(|genre| genre.name.clone())
            .chain(self.kind.clone().filter(|kind| !kind.trim().is_empty()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut description = String::new();
        if let Some(html) = self
            .description
            .as_deref()
            .filter(|html| !html.trim().is_empty())
        {
            description.push_str(&description_from_html(html));
        }
        let alt_names: Vec<&str> = [
            self.original_name.as_deref(),
            self.alternate_names.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|name| !name.trim().is_empty())
        .collect();
        if !alt_names.is_empty() {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Alternativní názvy: ");
            description.push_str(&alt_names.join(", "));
        }
        if let Some(state) = self
            .state
            .as_deref()
            .map(str::trim)
            .filter(|state| !state.is_empty())
        {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Stav originálu: ");
            description.push_str(state);
        }
        let extra_info = self
            .state
            .as_deref()
            .map(str::trim)
            .filter(|state| !state.is_empty())
            .map_or_default(|state| {
                vec![ExtraInfo {
                    label: "Stav originálu".to_owned(),
                    value: state.to_owned(),
                }]
            });
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .thumbnail
                .as_deref()
                .and_then(|thumbnail| resolve_url(BASE_URL, thumbnail)),
            author: self
                .author
                .clone()
                .filter(|author| !author.trim().is_empty()),
            genre: (!genre.is_empty()).then_some(genre),
            status: crate::parse::status_code(self.translate_state.as_deref()),
            description: (!description.is_empty()).then_some(description),
            alt_titles: alt_names.into_iter().map(str::to_owned).collect(),
            original_language: self
                .kind
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            extra_info,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterGroupDto {
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i64,
    #[serde(rename = "nameFixed")]
    name_fixed: String,
    #[serde(default)]
    created: Option<DateDto>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_id: &str) -> SChapter {
        let number = self.name_fixed.parse::<f32>().ok();
        let number_f64 = self.name_fixed.parse::<f64>().ok();
        let name = number.map_or_else(
            || self.name_fixed.clone(),
            |number| format!("{number}. kapitola"),
        );
        let mut memo = Map::new();
        memo.insert(MANGA_ID.to_owned(), Value::from(manga_id));
        SChapter {
            url: self.id.to_string(),
            name,
            chapter_number: number.unwrap_or(-1.0),
            number: number_f64.map(chapter_number_string),
            date_upload: chapter_date(self.created.as_ref().map(|created| created.date.as_str())),
            memo,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct DateDto {
    pub date: String,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub image: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapters_are_named_from_their_number() {
        let chapter: ChapterDto = serde_json::from_str(
            r#"{"id":14952,"nameFixed":"200","created":{"date":"2023-06-07 05:58:14.000000"}}"#,
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let chapter = chapter.to_schapter("198");
        assert_eq!(chapter.name, "200. kapitola");
        assert_eq!(chapter.chapter_number, 200.0);
        assert_eq!(chapter.url, "14952");
        assert_eq!(*chapter.memo.get(MANGA_ID).unwrap(), "198");

        let named: ChapterDto = serde_json::from_str(r#"{"id":1,"nameFixed":"Extra"}"#)
            .unwrap_or_else(|error| panic!("{error}"));
        let named = named.to_schapter("1");
        assert_eq!(named.name, "Extra");
        assert_eq!(named.chapter_number, -1.0);
        assert_eq!(named.date_upload, 0);
    }
}
