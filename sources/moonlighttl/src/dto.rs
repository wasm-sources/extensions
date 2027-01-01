use std::fmt::Write;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde::de::{self, Deserializer, Visitor};

use crate::i18n::Strings;

#[derive(Debug, Deserialize)]
pub(crate) struct ResponseDto<T> {
    pub response: T,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SeriesDto {
    pub name: String,
    #[serde(rename = "alternativeName", default)]
    pub alternative_name: Option<String>,
    pub slug: String,
    #[serde(rename = "sinopsis", default)]
    pub synopsis: Option<String>,
    #[serde(rename = "urlImg", default)]
    pub thumbnail: Option<String>,
    #[serde(rename = "actualizacionCap", default)]
    pub last_chapter_date: Option<String>,
    #[serde(rename = "created_at", default)]
    pub created_at: Option<String>,
    #[serde(rename = "state_id", default = "some_zero_i32")]
    pub status: Option<i32>,
    #[serde(default)]
    pub genders: Vec<GenderDto>,
    #[serde(rename = "lastChapters", default)]
    pub chapters: Vec<ChapterDto>,
    #[serde(default)]
    pub trending: Option<TrendingDto>,
    #[serde(rename = "autors", default)]
    pub authors: Vec<AuthorDto>,
    #[serde(default)]
    pub artists: Vec<ArtistDto>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct TrendingDto {
    #[serde(rename = "visitas", default = "some_zero_i64")]
    pub views: Option<i64>,
    #[serde(rename = "mensual", default = "some_zero_i64")]
    pub monthly_views: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct GenderDto {
    pub gender: DetailDataNameDto,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AuthorDto {
    #[serde(rename = "autor")]
    pub author: DetailDataNameDto,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ArtistDto {
    pub artist: DetailDataNameDto,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DetailDataNameDto {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "num", deserialize_with = "deserialize_f32")]
    pub number: f32,
    #[serde(default)]
    pub name: Option<String>,
    pub slug: String,
    #[serde(rename = "created_at")]
    pub date: String,
}

fn deserialize_f32<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    struct F32Visitor;

    impl Visitor<'_> for F32Visitor {
        type Value = f32;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a float or stringified float")
        }

        fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "matches Kotlin Float deserialization"
            )]
            Ok(value as f32)
        }

        fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "matches Kotlin Float deserialization"
            )]
            Ok(value as f32)
        }

        fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "matches Kotlin Float deserialization"
            )]
            Ok(value as f32)
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
            value
                .parse::<f32>()
                .map_err(|_error| E::custom(format!("invalid float string: {value}")))
        }
    }

    deserializer.deserialize_any(F32Visitor)
}

#[expect(clippy::unnecessary_wraps, reason = "serde default for Option<i32>")]
const fn some_zero_i32() -> Option<i32> {
    Some(0)
}

#[expect(clippy::unnecessary_wraps, reason = "serde default for Option<i64>")]
const fn some_zero_i64() -> Option<i64> {
    Some(0)
}

impl SeriesDto {
    #[must_use]
    pub(crate) fn is_novel(&self) -> bool {
        self.kind.as_deref() == Some("novela")
    }

    #[must_use]
    pub(crate) fn views(&self) -> Option<i64> {
        self.trending.as_ref().and_then(|trending| trending.views)
    }

    #[must_use]
    pub(crate) fn monthly_views(&self) -> i64 {
        self.trending
            .as_ref()
            .and_then(|trending| trending.monthly_views)
            .unwrap_or(0)
    }

    #[must_use]
    pub(crate) fn to_smanga(&self, series_path: &str) -> SManga {
        SManga {
            url: format!("{series_path}/{}", self.slug),
            title: Some(self.name.clone()),
            thumbnail_url: self.thumbnail.clone(),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_smanga_details(&self, url: String, intl: &Strings) -> SManga {
        let mut description = self.synopsis.clone();
        if let Some(alt) = self.alternative_name.as_deref()
            && !alt.trim().is_empty()
        {
            let mut desc = description.unwrap_or_else(|| "null".to_owned());
            if !desc.trim().is_empty() && desc != "null" {
                desc.push_str("\n\n");
            }
            let _formatted = write!(desc, "{}: {alt}", intl.alternative_names);
            description = Some(desc);
        }
        let genre = self
            .genders
            .iter()
            .map(|entry| entry.gender.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let author = self
            .authors
            .iter()
            .map(|entry| entry.author.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let artist = self
            .artists
            .iter()
            .map(|entry| entry.artist.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url,
            title: Some(self.name.clone()),
            thumbnail_url: self.thumbnail.clone(),
            description,
            genre: Some(genre),
            author: Some(author),
            artist: Some(artist),
            initialized: true,
            ..SManga::default()
        }
    }
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(
        &self,
        series_path: &str,
        series_slug: &str,
        intl: &Strings,
    ) -> SChapter {
        let mut name = format!("{} {}", intl.chapter, format_chapter_number(self.number));
        if let Some(title) = self.name.as_deref()
            && !title.trim().is_empty()
        {
            let _formatted = write!(name, " - {title}");
        }
        SChapter {
            url: format!("{series_path}/{series_slug}/{}", self.slug),
            name,
            date_upload: parse_iso_instant(&self.date),
            ..SChapter::default()
        }
    }
}

#[must_use]
pub(crate) fn format_chapter_number(number: f32) -> String {
    let formatted = format!("{number}");
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

#[must_use]
pub(crate) fn parse_iso_instant(date: &str) -> i64 {
    DateTime::parse_from_rfc3339(date).map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n;

    #[test]
    fn deserializes_chapter_number_from_number_or_string() {
        let from_str: ChapterDto = serde_json::from_str(
            r#"{"num": "97", "slug": "chapter-97", "created_at": "2026-11-01T17:55:12.000Z"}"#,
        )
        .unwrap();
        assert_eq!(format_chapter_number(from_str.number), "97");

        let from_num: ChapterDto = serde_json::from_str(
            r#"{"num": 50.1, "slug": "chapter-50_1", "created_at": "2026-11-01T17:55:12.000Z"}"#,
        )
        .unwrap();
        assert_eq!(format_chapter_number(from_num.number), "50.1");
    }

    #[test]
    fn formats_chapter_numbers_like_kotlin() {
        assert_eq!(format_chapter_number(60.0), "60");
        assert_eq!(format_chapter_number(50.1), "50.1");
        assert_eq!(format_chapter_number(0.5), "0.5");
    }

    #[test]
    fn parses_iso_instants_and_returns_zero_on_invalid() {
        assert_eq!(
            parse_iso_instant("2026-11-01T17:55:12.000Z"),
            1_793_555_712_000
        );
        assert_eq!(parse_iso_instant("not-a-date"), 0);
    }

    #[test]
    fn builds_chapter_with_optional_title() {
        let chapter = ChapterDto {
            number: 50.1,
            name: Some("Reseña".to_owned()),
            slug: "capitulo-50_1".to_owned(),
            date: "2026-11-01T17:55:12.000Z".to_owned(),
        };
        let built = chapter.to_schapter("/ver", "test-slug", i18n::for_lang("es"));
        assert_eq!(built.name, "Capítulo 50.1 - Reseña");
        assert_eq!(built.url, "/ver/test-slug/capitulo-50_1");
        assert_eq!(built.date_upload, 1_793_555_712_000);
    }

    #[test]
    fn appends_alternative_names_to_description() {
        let series: SeriesDto = serde_json::from_str(
            r#"{
                "name": "Test",
                "alternativeName": "Alt",
                "slug": "test",
                "sinopsis": "Body"
            }"#,
        )
        .unwrap();
        let details = series.to_smanga_details("/ver/test".to_owned(), i18n::for_lang("es"));
        assert_eq!(
            details.description.as_deref(),
            Some("Body\n\nNombres alternativos: Alt")
        );
        assert_eq!(details.author.as_deref(), Some(""));
        assert_eq!(details.artist.as_deref(), Some(""));
        assert_eq!(details.genre.as_deref(), Some(""));
    }
}
