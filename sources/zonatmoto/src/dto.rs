use crate::labels::{DEMOGRAPHIES, GENRES, STATUSES, TYPES};
use chrono::NaiveDateTime;
use ext_common::api::{ContentRating, SChapter, SManga};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct List<T> {
    pub items: Vec<T>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct Pagination {
    pub has_next: bool,
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct Reader {
    pub chapter: ChapterDetails,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetails {
    jit: String,
    images: Vec<ChapterImage>,
}

impl ChapterDetails {
    #[must_use]
    pub(crate) fn jit(&self) -> &str {
        &self.jit
    }

    #[must_use]
    pub(crate) fn images_sorted(&self) -> Vec<String> {
        let mut images: Vec<&ChapterImage> = self.images.iter().collect();
        images.sort_by_key(|image| image.page_number);
        images.iter().map(|image| image.image_url.clone()).collect()
    }
}

#[derive(Deserialize)]
struct ChapterImage {
    image_url: String,
    page_number: i32,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    slug: String,
    title: String,
    subtitle: String,
    alt_titles: Vec<String>,
    synonyms: Vec<Synonym>,
    #[serde(deserialize_with = "decimal")]
    score: f64,
    is_erotic: Option<i32>,
    types: Vec<i32>,
    demography: Vec<i32>,
    overview: String,
    cover: Option<String>,
    author: Vec<Name>,
    status: Vec<i32>,
    genres: Vec<i32>,
}

#[derive(Deserialize)]
struct Synonym {
    text: String,
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

fn decimal<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Decimal {
        Number(f64),
        Text(String),
    }
    match Decimal::deserialize(d)? {
        Decimal::Number(n) => Ok(n),
        Decimal::Text(s) => s.parse().map_err(serde::de::Error::custom),
    }
}

fn entity(name: &str) -> Option<char> {
    match name {
        "lt" | "LT" => Some('<'),
        "gt" | "GT" => Some('>'),
        "amp" | "AMP" => Some('&'),
        "quot" | "QUOT" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let digits = name.strip_prefix('#')?;
            let code = if let Some(hex) = digits.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                digits.parse().ok()?
            };
            char::from_u32(code)
        }
    }
}

fn unescape(text: &str) -> String {
    let mut parts = text.split('&');
    let mut result = parts.next().unwrap_or("").to_owned();
    for part in parts {
        if let Some((name, rest)) = part.split_once(';')
            && let Some(decoded) = entity(name)
        {
            result.push(decoded);
            result.push_str(rest);
        } else {
            result.push('&');
            result.push_str(part);
        }
    }
    result
}

fn label(table: &[(i32, &'static str)], id: i32) -> Option<&'static str> {
    table
        .iter()
        .find(|(key, _)| *key == id)
        .map(|(_, name)| *name)
}

impl Manga {
    pub(crate) fn into_smanga(self, uploads: &str) -> SManga {
        let title = unescape(&self.title);
        let main_title = title.to_lowercase();
        let mut seen = HashSet::new();
        let alt_titles = self
            .alt_titles
            .into_iter()
            .chain(self.synonyms.into_iter().map(|s| s.text))
            .chain([self.subtitle])
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s.to_lowercase() != main_title && seen.insert(s.clone()))
            .collect();
        let author = self
            .author
            .iter()
            .map(|a| unescape(&a.name))
            .collect::<Vec<_>>()
            .join(", ");
        let mut description = MarkdownDescription::default();
        let overview = unescape(&self.overview);
        if overview != "Información no completada" {
            description.description_text(&overview);
        }
        let mut genres = Vec::new();
        for (ids, table) in [
            (&self.types, TYPES),
            (&self.demography, DEMOGRAPHIES),
            (&self.genres, GENRES),
        ] {
            for name in ids.iter().filter_map(|id| label(table, *id)) {
                if !genres.contains(&name) {
                    genres.push(name);
                }
            }
        }
        SManga {
            url: self.slug,
            title: Some(title),
            alt_titles,
            author: (!author.is_empty()).then_some(author),
            thumbnail_url: self.cover.map(|cover| format!("{uploads}{cover}")),
            description: description.build(),
            original_language: self
                .types
                .iter()
                .find_map(|id| comic_type_language(label(TYPES, *id)?))
                .map(str::to_owned),
            genres: genres.into_iter().map(str::to_owned).collect(),
            status: match self.status.iter().find_map(|id| label(STATUSES, *id)) {
                Some("Publicándose") => 1,
                Some("Finalizado") => 2,
                Some("Pausado") => 6,
                Some("Cancelado") => 5,
                _ => 0,
            },
            content_rating: (self.is_erotic == Some(1)).then_some(ContentRating::Adults),
            rating: if self.score > 0.0 {
                rating_from_scale(self.score, 10.0, None)
            } else {
                None
            },
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterItem {
    id: i64,
    #[serde(deserialize_with = "decimal")]
    chapter_number: f64,
    group: Option<Name>,
    title: String,
    slug: String,
    release_date: Option<String>,
}

impl ChapterItem {
    pub(crate) fn into_schapter(self, manga_slug: &str) -> SChapter {
        let number = chapter_number_string(self.chapter_number);
        let mut name = format!("Capítulo {number}");
        let suffix = self.title.rsplit("Capítulo ").next().unwrap_or("").trim();
        if suffix.parse::<f64>() != Ok(self.chapter_number) {
            name.push_str(" - ");
            name.push_str(&self.title);
        }
        SChapter {
            url: format!("{manga_slug}/{}#{}", self.slug, self.id),
            name,
            chapter_number: number.parse().unwrap_or(-1.0),
            number: Some(number),
            scanlators: self.group.into_iter().map(|g| g.name).collect(),
            date_upload: self
                .release_date
                .and_then(|date| NaiveDateTime::parse_from_str(&date, "%Y-%m-%d %H:%M:%S").ok())
                .map_or(0, |date| date.and_utc().timestamp_millis()),
            ..SChapter::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_titles_only_ignore_case_against_the_main_title() {
        let manga: Manga = serde_json::from_str(
            r#"{
            "slug":"a","title":"A &amp; B","subtitle":"Other",
            "alt_titles":["a & b","Other"],"synonyms":[{"text":"OTHER"}],
            "overview":"Información no completada","author":[{"name":"Jos&#233;"}],
            "score":0,"types":[14],"demography":[],"genres":[],"status":[12922,12]
        }"#,
        )
        .unwrap();
        let details = manga.into_smanga("https://x/uploads");
        assert_eq!(details.alt_titles, ["Other", "OTHER"]);
        assert_eq!(details.author.as_deref(), Some("José"));
        assert_eq!(details.description, None);
        assert_eq!(details.status, 6);
    }

    #[test]
    fn chapters_keep_distinct_titles_and_utc_dates() {
        let item:ChapterItem=serde_json::from_str(r#"{"id":510493,"chapter_number":"215.50","title":"Epílogo","slug":"epilogo","release_date":"2025-05-19 00:00:00"}"#).unwrap();
        let chapter = item.into_schapter("circles");
        assert_eq!(chapter.url, "circles/epilogo#510493");
        assert_eq!(chapter.name, "Capítulo 215.5 - Epílogo");
        assert_eq!(chapter.date_upload, 1_747_612_800_000);
    }
    #[test]
    fn chapter_images_are_sorted_by_page() {
        let details: ChapterDetails = serde_json::from_str(
            r#"{"jit":"a/b","images":[{"image_url":"2.webp","page_number":2},{"image_url":"1.webp","page_number":1}]}"#,
        )
        .unwrap();
        assert_eq!(details.jit(), "a/b");
        assert_eq!(details.images_sorted(), vec!["1.webp", "2.webp"]);
    }
}
