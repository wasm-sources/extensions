use std::collections::{HashMap, HashSet};

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use serde::Deserialize;
use url::Url;

use crate::date::parse_iso_date;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

#[derive(Deserialize)]
pub(crate) struct SeriesListDto {
    #[serde(default)]
    pub series: Vec<SeriesDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    pub id: String,
    #[serde(default)]
    titles: HashMap<String, Option<String>>,
    #[serde(default)]
    descriptions: HashMap<String, Option<String>>,
    cover: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    status: Option<String>,
    #[serde(default)]
    pub display_order: i32,
}

impl SeriesDto {
    #[must_use]
    pub(crate) fn url(&self, lang: &str) -> String {
        format!("/series/{}.html?lang={lang}", self.id)
    }

    pub(crate) fn to_smanga(&self, base_url: &str, lang: &str) -> Result<SManga, SourceError> {
        let title = localized(&self.titles, lang)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        Ok(SManga {
            url: self.url(lang),
            title: Some(title),
            thumbnail_url: self
                .cover
                .as_deref()
                .and_then(|cover| resolve(base_url, cover)),
            author: join_or_none(&self.authors),
            genre: join_or_none(&self.tags),
            status: match self.status.as_deref() {
                Some("ongoing") => STATUS_ONGOING,
                Some("completed") => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            },
            description: crate::markdown::description(
                &localized(&self.descriptions, lang).unwrap_or_default(),
            ),
            ..SManga::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ComicListDto {
    #[serde(default)]
    pub comics: Vec<ComicDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicDto {
    pub lang: String,
    pub title: String,
    cover: Option<String>,
    pub date: String,
    pub url: String,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(rename = "private", default)]
    exclusive: bool,
    #[serde(default)]
    pub hidden: bool,
    pub series_id: Option<String>,
    pub issue_number: Option<i32>,
}

impl ComicDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: self.url.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover
                .as_deref()
                .and_then(|cover| resolve(base_url, cover)),
            author: join_or_none(&self.authors),
            genre: join_or_none(&self.tags),
            status: STATUS_COMPLETED,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        SChapter {
            url: self.url.clone(),
            name: if self.exclusive {
                format!("🔒 {}", self.title)
            } else {
                self.title.clone()
            },
            chapter_number: self.issue_number.map_or(-1.0, issue_number),
            date_upload: parse_iso_date(&self.date),
            ..SChapter::default()
        }
    }
}

fn issue_number(number: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let number = number as f32;
    number
}

#[derive(Deserialize)]
pub(crate) struct ReaderComicDto {
    #[serde(default)]
    pub pages: Vec<String>,
}

fn localized(entries: &HashMap<String, Option<String>>, lang: &str) -> Option<String> {
    let first = entries.get(lang).and_then(Option::as_deref);
    let spanish = entries.get("es").and_then(Option::as_deref);
    first
        .into_iter()
        .chain(spanish)
        .chain(entries.values().filter_map(Option::as_deref))
        .find(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

fn join_or_none(values: &[String]) -> Option<String> {
    let joined = values.join(", ");
    (!joined.is_empty()).then_some(joined)
}

#[must_use]
pub(crate) fn resolve(base: &str, value: &str) -> Option<String> {
    Url::parse(base)
        .ok()
        .and_then(|base| base.join(value).ok())
        .map(Into::into)
}

pub(crate) struct Catalogue {
    pub series: Vec<SeriesDto>,
    pub comics: Vec<ComicDto>,
}

impl Catalogue {
    pub(crate) fn entries(&self, lang: &str) -> Result<Vec<(SManga, String)>, SourceError> {
        let ids: HashSet<&str> = self
            .series
            .iter()
            .map(|series| series.id.as_str())
            .collect();
        let mut ordered: Vec<&SeriesDto> = self.series.iter().collect();
        ordered.sort_by_key(|series| series.display_order);
        let mut entries = Vec::new();
        for series in ordered {
            let dates: Vec<&str> = self
                .comics
                .iter()
                .filter(|comic| comic.series_id.as_deref() == Some(series.id.as_str()))
                .map(|comic| comic.date.as_str())
                .collect();
            let Some(newest) = dates.iter().copied().max() else {
                continue;
            };
            entries.push((series.to_smanga(crate::BASE_URL, lang)?, newest.to_owned()));
        }
        for comic in &self.comics {
            if comic
                .series_id
                .as_deref()
                .is_some_and(|id| ids.contains(id))
            {
                continue;
            }
            entries.push((comic.to_smanga(crate::BASE_URL), comic.date.clone()));
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(json: &str) -> SeriesDto {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn localized_text_prefers_the_language_then_spanish() {
        let entry = series(
            r#"{"id":"x","titles":{"es":"Español","en":"English","pt":""},
                "descriptions":{"es":"  ","en":"Text"}}"#,
        );
        assert_eq!(
            entry
                .to_smanga("https://d9comics.com", "pt")
                .unwrap()
                .title
                .as_deref(),
            Some("Español")
        );
        assert_eq!(
            entry
                .to_smanga("https://d9comics.com", "en")
                .unwrap()
                .title
                .as_deref(),
            Some("English")
        );
        assert_eq!(
            entry
                .to_smanga("https://d9comics.com", "en")
                .unwrap()
                .description
                .as_deref(),
            Some("Text")
        );
    }

    #[test]
    fn comics_become_chapters_with_numbers_and_utc_dates() {
        let comic: ComicDto = serde_json::from_str(
            r#"{"lang":"en","title":"Black Sheep #1","cover":"/a.jpg","date":"2024-12-03",
                "url":"/comics-online-en/black-sheep-issue-1","authors":["A","B"],
                "tags":["acción"],"private":false,"hidden":false,"seriesId":"x","issueNumber":1}"#,
        )
        .unwrap();
        let chapter = comic.to_schapter();
        assert_eq!(chapter.name, "Black Sheep #1");
        assert_eq!(chapter.chapter_number, 1.0);
        assert_eq!(chapter.date_upload, 1_733_184_000_000);
        let manga = comic.to_smanga("https://d9comics.com");
        assert_eq!(manga.author.as_deref(), Some("A, B"));
        assert_eq!(manga.genre.as_deref(), Some("acción"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://d9comics.com/a.jpg")
        );
        assert_eq!(manga.update_strategy, UpdateStrategy::OnlyFetchOnce);
    }

    #[test]
    fn exclusive_comics_are_marked_and_numberless_chapters_default() {
        let comic: ComicDto = serde_json::from_str(
            r#"{"lang":"es","title":"Humoradas","date":"2026-10-12",
                "url":"/private/comics-online-es/x","private":true}"#,
        )
        .unwrap();
        let chapter = comic.to_schapter();
        assert_eq!(chapter.name, "🔒 Humoradas");
        assert_eq!(chapter.chapter_number, -1.0);
    }

    #[test]
    fn entries_put_series_first_by_display_order() {
        let catalogue = Catalogue {
            series: vec![
                series(r#"{"id":"b","titles":{"en":"B"},"displayOrder":2}"#),
                series(r#"{"id":"a","titles":{"en":"A"},"displayOrder":1}"#),
                series(r#"{"id":"empty","titles":{"en":"E"},"displayOrder":0}"#),
            ],
            comics: vec![
                serde_json::from_str(
                    r#"{"lang":"en","title":"B1","date":"2024-12-01","url":"/b1","seriesId":"b","issueNumber":1}"#,
                )
                .unwrap(),
                serde_json::from_str(
                    r#"{"lang":"en","title":"A1","date":"2024-12-05","url":"/a1","seriesId":"a","issueNumber":1}"#,
                )
                .unwrap(),
                serde_json::from_str(
                    r#"{"lang":"en","title":"Loose","date":"2024-11-30","url":"/loose"}"#,
                )
                .unwrap(),
            ],
        };
        let entries = catalogue.entries("en").unwrap();
        let urls: Vec<&str> = entries
            .iter()
            .map(|(manga, _)| manga.url.as_str())
            .collect();
        assert_eq!(
            urls,
            vec!["/series/a.html?lang=en", "/series/b.html?lang=en", "/loose"]
        );
        let dates: Vec<&str> = entries.iter().map(|(_, date)| date.as_str()).collect();
        assert_eq!(dates, vec!["2024-12-05", "2024-12-01", "2024-11-30"]);
    }
}
