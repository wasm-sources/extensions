use std::collections::HashSet;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use url::Url;

use crate::markdown::MarkdownDescription;

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    pub data: Vec<T>,
}

#[derive(Deserialize)]
pub(crate) struct List<T> {
    pub data: Vec<T>,
    pub meta: Meta,
}

#[derive(Deserialize)]
pub(crate) struct Meta {
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct WorkId {
    pub work_id: String,
}

#[derive(Deserialize)]
pub(crate) struct Work {
    id: String,
    title: String,
    description: Option<String>,
    cover_url: Option<String>,
    author: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Metadata {
    alternative_titles: Vec<String>,
    tags: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Genre {
    pub slug: String,
    pub name_en: String,
    #[serde(default)]
    pub work_count: i32,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    id: String,
    #[serde(rename = "chapter_number")]
    number: f64,
    title: Option<String>,
    pub coins: i32,
    created_at: Option<String>,
    #[serde(default)]
    pub images: Vec<String>,
}

impl Work {
    pub(crate) fn into_manga(
        self,
        api: &Url,
        metadata: Option<Metadata>,
        genres: Vec<Genre>,
    ) -> SManga {
        let status = match self.status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            _ => 0,
        };
        let (alt_titles, tags) =
            metadata.map_or_default(|meta| (meta.alternative_titles, meta.tags));
        let name = self.title.to_lowercase();
        let alt_titles = alt_titles
            .into_iter()
            .filter(|title| title.to_lowercase() != name)
            .collect::<Vec<_>>();
        let mut description = MarkdownDescription::default();
        description.description(self.description.as_deref());
        description.alt_titles(&alt_titles, "Also known as");
        let mut seen = HashSet::new();
        let genre = genres
            .into_iter()
            .map(|genre| genre.name_en)
            .chain(tags)
            .map(|tag| {
                let mut chars = tag.chars();
                chars
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .chain(chars)
                    .collect::<String>()
            })
            .filter(|tag| seen.insert(tag.to_lowercase()))
            .collect::<Vec<_>>()
            .join(", ");

        SManga {
            url: self.id,
            title: Some(self.title),
            thumbnail_url: self
                .cover_url
                .filter(|url| !url.is_empty())
                .and_then(|url| api.join(&url).ok())
                .map(Into::into),
            author: self
                .author
                .filter(|name| !name.trim().is_empty() && name != "n/a")
                .map(|name| name.replace(" / ", ", ")),
            description: description.build(),
            alt_titles,
            genres: genre
                .split(", ")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            genre: (!genre.is_empty()).then_some(genre),
            status,
            ..SManga::default()
        }
    }
}

impl Chapter {
    pub(crate) fn into_chapter(self) -> SChapter {
        let number = self.number.to_string();
        let label = format!("Chapter {number}");
        let title = self.title.as_deref().map(str::trim).filter(|title| {
            let lower = title.to_lowercase();
            !title.is_empty() && lower != number && !title.eq_ignore_ascii_case(&label)
        });
        let name = title.map_or_else(|| label.clone(), |title| format!("{label} — {title}"));
        SChapter {
            url: self.id,
            name,
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            content_access: if self.coins > 0 {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter number is f32"
            )]
            chapter_number: self.number as f32,
            date_upload: chapter_date(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

fn chapter_date(value: Option<&str>) -> i64 {
    value
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |value| value.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_date_uses_the_timestamp_offset() {
        assert_eq!(chapter_date(Some("1970-01-01T01:00:02.345+01:00")), 2345);
        assert_eq!(chapter_date(Some("1970-01-01")), 0);
        assert_eq!(chapter_date(None), 0);
    }

    #[test]
    fn chapter_title_omits_the_redundant_number_and_marks_paid_chapters() {
        let chapter = Chapter {
            id: "chapter-id".to_owned(),
            number: 3.5,
            title: Some(" chapter 3.5 ".to_owned()),
            coins: 1,
            created_at: None,
            images: Vec::new(),
        };
        let item = chapter.into_chapter();
        assert_eq!(item.name, "Chapter 3.5");
        assert_eq!(item.content_access, ext_common::api::ContentAccess::Locked);
        assert_eq!(item.number.as_deref(), Some("3.5"));
    }
}
