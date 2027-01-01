use std::collections::HashMap;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatestDto {
    pub items: Vec<SeriesDto>,
    pub current_page: i32,
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct SeriesPageDto {
    pub serie: SeriesDto,
    #[serde(rename = "sortedChapters")]
    pub sorted_chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub slug: String,
    pub title: String,
    #[serde(rename = "title_en", default)]
    title_en: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(rename = "synopsis_en", default)]
    synopsis_en: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
}

impl SeriesDto {
    pub(crate) fn to_smanga(&self, english: bool) -> SManga {
        let title = if english {
            self.title_en.clone().unwrap_or_else(|| self.title.clone())
        } else {
            self.title.clone()
        };
        let description = if english {
            self.synopsis_en.clone().or_else(|| self.synopsis.clone())
        } else {
            self.synopsis.clone()
        };
        let genre = self
            .kind
            .iter()
            .chain(self.genres.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: self.slug.clone(),
            title: Some(title),
            artist: None,
            author: None,
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            description,
            genre: (!genre.is_empty()).then_some(genre),
            status: self.status_code(),
            thumbnail_url: self.cover.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn status_code(&self) -> i32 {
        let status = self.status.as_deref().unwrap_or_default().to_lowercase();
        if status.contains("emisi") {
            ONGOING
        } else if status.contains("final") || status.contains("complet") {
            COMPLETED
        } else if status.contains("paus") {
            ON_HIATUS
        } else if status.contains("cancel") {
            CANCELLED
        } else {
            0
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    number: f64,
    title: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(rename = "is_paid_chapter", default)]
    is_paid: bool,
    #[serde(default = "default_true")]
    can_read: bool,
}

fn default_true() -> bool {
    true
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, slug: &str) -> SChapter {
        let name = self.title.clone();
        SChapter {
            url: format!("{slug}/{}", chapter_slug(self.number)),
            name,
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            content_access: if self.is_paid && !self.can_read {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "Only the legacy chapter_number field requires f32"
            )]
            chapter_number: self.number as f32,
            scanlator: None,
            date_upload: parse_instant_ms(self.date.as_deref()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderDto {
    pub initial_chapter_data: HashMap<String, Vec<String>>,
}

pub(crate) fn chapter_slug(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

pub(crate) fn parse_instant_ms(date: Option<&str>) -> i64 {
    let Some(text) = date else {
        return 0;
    };
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(
        number: f64,
        title: &str,
        date: Option<&str>,
        is_paid: bool,
        can_read: bool,
    ) -> ChapterDto {
        ChapterDto {
            number,
            title: title.to_owned(),
            date: date.map(str::to_owned),
            is_paid,
            can_read,
        }
    }

    #[test]
    fn chapter_urls_drop_a_trailing_point_zero() {
        assert_eq!(chapter_slug(114.5), "114.5");
        assert_eq!(chapter_slug(96.0), "96");
        let built = chapter(1.0, "Capítulo 1", None, false, true).to_schapter("slug");
        assert_eq!(built.url, "slug/1");
    }

    #[test]
    fn dates_are_parsed_as_instants_and_zero_when_absent() {
        assert_eq!(
            parse_instant_ms(Some("2026-10-08T09:22:51.602647+00:00")),
            1_791_451_371_602
        );
        assert_eq!(parse_instant_ms(None), 0);
        assert_eq!(parse_instant_ms(Some("not a date")), 0);
    }

    #[test]
    fn paid_chapters_report_access_separately() {
        let locked = chapter(2.0, "Capítulo 2", None, true, false).to_schapter("slug");
        assert_eq!(locked.name, "Capítulo 2");
        assert!(matches!(
            locked.content_access,
            ext_common::api::ContentAccess::Locked
        ));
        let open = chapter(2.0, "Capítulo 2", None, true, true).to_schapter("slug");
        assert_eq!(open.name, "Capítulo 2");
    }

    #[test]
    fn statuses_follow_the_original_substring_checks() {
        let series = |status: Option<&str>| SeriesDto {
            slug: String::new(),
            title: String::new(),
            title_en: None,
            cover: None,
            kind: None,
            status: status.map(str::to_owned),
            synopsis: None,
            synopsis_en: None,
            genres: Vec::new(),
        };
        assert_eq!(series(Some("En emisión")).status_code(), ONGOING);
        assert_eq!(series(Some("Finalizado")).status_code(), COMPLETED);
        assert_eq!(series(Some("En pausa")).status_code(), ON_HIATUS);
        assert_eq!(series(Some("Cancelado")).status_code(), CANCELLED);
        assert_eq!(series(Some("Proximo")).status_code(), 0);
        assert_eq!(series(None).status_code(), 0);
    }

    #[test]
    fn english_details_prefer_the_english_fields() {
        let series = SeriesDto {
            slug: "slug".to_owned(),
            title: "Título".to_owned(),
            title_en: Some("Title".to_owned()),
            cover: None,
            kind: Some("manhwa".to_owned()),
            status: None,
            synopsis: Some("Sinopsis".to_owned()),
            synopsis_en: None,
            genres: vec!["drama".to_owned()],
        };
        let manga = series.to_smanga(true);
        assert_eq!(manga.title.as_deref(), Some("Title"));
        assert_eq!(manga.description.as_deref(), Some("Sinopsis"));
        assert_eq!(manga.genre.as_deref(), Some("manhwa, drama"));
        assert_eq!(series.to_smanga(false).title.as_deref(), Some("Título"));
        assert_eq!(
            series.to_smanga(false).genre.as_deref(),
            Some("manhwa, drama")
        );
    }
}
