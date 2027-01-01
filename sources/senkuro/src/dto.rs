use std::collections::HashMap;

use chrono::{DateTime, NaiveDateTime};
use ext_common::api::{SChapter, SManga};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use serde::Deserialize;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_UPCOMING: i32 = 8;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiSearchResponseDto {
    pub manga_tachiyomi_search: TachiyomiSearchesDto,
}

#[derive(Deserialize)]
pub(crate) struct TachiyomiSearchesDto {
    pub mangas: Vec<TachiyomiSearchMangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiSearchMangaDto {
    pub id: String,
    pub slug: String,
    pub titles: Option<Vec<TitleDto>>,
    pub cover: Option<CoverDto>,
}

impl TachiyomiSearchMangaDto {
    #[must_use]
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: format!("{},,{}", self.id, self.slug),
            title: Some(pick_title(self.titles.as_deref())),
            thumbnail_url: self.cover.and_then(|c| c.original).map(|o| o.url),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct CoverDto {
    pub original: Option<ImageSizeDto>,
}

#[derive(Deserialize)]
pub(crate) struct ImageSizeDto {
    pub url: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct TitleDto {
    pub lang: String,
    pub content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiMangaInfoResponseDto {
    pub manga_tachiyomi_info: Option<TachiyomiMangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiMangaDto {
    pub id: String,
    pub slug: String,
    pub titles: Option<Vec<TitleDto>>,
    pub alternative_names: Option<Vec<TitleDto>>,
    pub localizations: Option<Vec<LocalizationDto>>,
    #[serde(rename = "type")]
    pub manga_type: Option<String>,
    pub status: Option<String>,
    pub rating: Option<String>,
    pub formats: Option<Vec<String>>,
    pub labels: Option<Vec<LabelDto>>,
    pub main_staff: Option<Vec<MainStaffDto>>,
    pub cover: Option<CoverDto>,
}

impl TachiyomiMangaDto {
    #[must_use]
    pub(crate) fn into_smanga(self) -> SManga {
        let author = self.main_staff.as_ref().map(|staff| {
            staff
                .iter()
                .filter(|member| {
                    member.roles.iter().any(|role| {
                        matches!(
                            role.as_str(),
                            "STORY" | "STORY_AND_ART" | "ORIGINAL_CREATOR"
                        )
                    })
                })
                .map(|member| member.person.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let artist = self.main_staff.as_ref().map(|staff| {
            staff
                .iter()
                .filter(|member| {
                    member
                        .roles
                        .iter()
                        .any(|role| matches!(role.as_str(), "ART" | "STORY_AND_ART"))
                })
                .map(|member| member.person.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });

        let title = pick_title(self.titles.as_deref());
        let description = self
            .localizations
            .as_ref()
            .and_then(|locs| locs.iter().find(|loc| loc.lang == "RU"))
            .and_then(|loc| loc.description.clone());
        let title_trimmed = title.trim();
        let mut alt_titles = Vec::new();
        for alt in self.alternative_names.iter().flatten() {
            let trimmed = alt.content.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !alt_titles
                    .iter()
                    .any(|existing: &String| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }

        let genre = build_genre_string(
            self.manga_type.as_deref(),
            self.rating.as_deref(),
            self.formats.as_deref(),
            self.labels.as_deref(),
        );
        let original_language = match self.manga_type.as_deref() {
            Some("OEL_MANGA") => Some("en"),
            Some("RU_MANGA") => Some("ru"),
            Some(other) => comic_type_language(other),
            None => None,
        }
        .map(str::to_owned);

        SManga {
            url: format!("{},,{}", self.id, self.slug),
            title: Some(title),
            artist,
            author,
            description,
            alt_titles,
            genre: Some(genre),
            original_language,
            status: parse_status(self.status.as_deref()),
            thumbnail_url: self.cover.and_then(|c| c.original).map(|o| o.url),
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct LocalizationDto {
    pub lang: String,
    pub description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LabelDto {
    pub root_id: Option<String>,
    pub slug: String,
    pub titles: Vec<TitleDto>,
}

#[derive(Deserialize)]
pub(crate) struct MainStaffDto {
    pub roles: Vec<String>,
    pub person: PersonDto,
}

#[derive(Deserialize)]
pub(crate) struct PersonDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiChaptersResponseDto {
    pub manga_tachiyomi_chapters: TachiyomiChaptersDto,
}

#[derive(Deserialize)]
pub(crate) struct TachiyomiChaptersDto {
    #[serde(default)]
    pub chapters: Vec<TachiyomiChapterDto>,
    #[serde(default)]
    pub teams: Vec<TachiyomiTeamDto>,
}

impl TachiyomiChaptersDto {
    #[must_use]
    pub(crate) fn into_chapters(self, manga_url: &str) -> Vec<SChapter> {
        let teams_map: HashMap<&str, &str> = self
            .teams
            .iter()
            .map(|team| (team.id.as_str(), team.name.as_str()))
            .collect();

        self.chapters
            .into_iter()
            .map(|chapter| {
                let scanlator = chapter
                    .team_ids
                    .iter()
                    .filter_map(|id| teams_map.get(id.as_str()).copied())
                    .collect::<Vec<_>>()
                    .join(", ");
                let date_str = chapter
                    .updated_at
                    .as_deref()
                    .or(chapter.created_at.as_deref());
                let parsed_number = chapter.number.parse::<f64>().ok();
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32 for pre-1.7 compatibility"
                )]
                let chapter_number = match parsed_number {
                    Some(value) if value.is_finite() => value as f32,
                    Some(_) => -1.0,
                    None => -2.0,
                };
                SChapter {
                    url: format!("{manga_url},,{},,{}", chapter.id, chapter.slug),
                    name: format!(
                        "{}. Глава {} {}",
                        chapter.volume,
                        chapter.number,
                        chapter.name.as_deref().unwrap_or("")
                    ),
                    date_upload: parse_iso_datetime(date_str),
                    chapter_number,
                    volume: chapter.volume.parse::<i32>().ok().map(|v| v.to_string()),
                    number: parsed_number.map(chapter_number_string),
                    scanlator: (!scanlator.is_empty()).then_some(scanlator),
                    ..SChapter::default()
                }
            })
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiChapterDto {
    pub id: String,
    pub team_ids: Vec<String>,
    pub slug: String,
    pub name: Option<String>,
    pub number: String,
    pub volume: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TachiyomiTeamDto {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiChapterPagesResponseDto {
    pub manga_tachiyomi_chapter_pages: TachiyomiChapterPagesDto,
}

#[derive(Deserialize)]
pub(crate) struct TachiyomiChapterPagesDto {
    pub pages: Vec<TachiyomiChapterPageDto>,
}

#[derive(Deserialize)]
pub(crate) struct TachiyomiChapterPageDto {
    pub url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TachiyomiSearchFiltersResponseDto {
    pub manga_tachiyomi_search_filters: TachiyomiSearchFiltersDto,
}

#[derive(Deserialize)]
pub(crate) struct TachiyomiSearchFiltersDto {
    pub labels: Vec<LabelDto>,
}

fn pick_title(titles: Option<&[TitleDto]>) -> String {
    let Some(titles) = titles else {
        return String::new();
    };
    titles
        .iter()
        .find(|title| title.lang == "RU")
        .or_else(|| titles.iter().find(|title| title.lang == "EN"))
        .or_else(|| titles.first())
        .map_or_default(|title| title.content.clone())
}

#[must_use]
pub(crate) fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    if !first.is_lowercase() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for upper in first.to_uppercase() {
        out.push(upper);
    }
    out.push_str(chars.as_str());
    out
}

fn build_genre_string(
    manga_type: Option<&str>,
    rating: Option<&str>,
    formats: Option<&[String]>,
    labels: Option<&[LabelDto]>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(name) = type_name(manga_type) {
        parts.push(name.to_owned());
    }
    if let Some(name) = age_name(rating) {
        parts.push(name.to_owned());
    }
    if let Some(formats) = formats {
        let joined = formats
            .iter()
            .filter_map(|slug| format_name(slug))
            .collect::<Vec<_>>()
            .join(", ");
        if !joined.is_empty() {
            parts.push(joined);
        }
    }
    if let Some(labels) = labels {
        let joined = labels
            .iter()
            .map(|label| {
                label
                    .titles
                    .iter()
                    .find(|title| title.lang == "RU")
                    .map_or("", |title| title.content.as_str())
            })
            .collect::<Vec<_>>()
            .join(", ");
        if !joined.is_empty() {
            parts.push(joined);
        }
    }

    parts
        .join(", ")
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(capitalize_first)
        .collect::<Vec<_>>()
        .join(", ")
}

#[must_use]
pub(crate) fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("FINISHED") => STATUS_COMPLETED,
        Some("ONGOING") => STATUS_ONGOING,
        Some("ANNOUNCE") => STATUS_UPCOMING,
        Some("HIATUS") => STATUS_ON_HIATUS,
        Some("CANCELLED") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn type_name(slug: Option<&str>) -> Option<&'static str> {
    match slug {
        Some("MANGA") => Some("Манга"),
        Some("MANHWA") => Some("Манхва"),
        Some("MANHUA") => Some("Маньхуа"),
        Some("COMICS") => Some("Комикс"),
        Some("OEL_MANGA") => Some("OEL Манга"),
        Some("RU_MANGA") => Some("РуМанга"),
        _ => None,
    }
}

fn age_name(slug: Option<&str>) -> Option<&'static str> {
    match slug {
        Some("GENERAL") => Some("0+"),
        Some("SENSITIVE") => Some("12+"),
        Some("QUESTIONABLE") => Some("16+"),
        Some("EXPLICIT") => Some("18+"),
        _ => None,
    }
}

fn format_name(slug: &str) -> Option<&'static str> {
    match slug {
        "DIGEST" => Some("Сборник"),
        "DOUJINSHI" => Some("Додзинси"),
        "IN_COLOR" => Some("В цвете"),
        "SINGLE" => Some("Сингл"),
        "WEB" => Some("Веб"),
        "WEBTOON" => Some("Вебтун"),
        "YONKOMA" => Some("Ёнкома"),
        "SHORT" => Some("Short"),
        _ => None,
    }
}

#[must_use]
pub(crate) fn parse_iso_datetime(input: Option<&str>) -> i64 {
    let Some(raw) = input else {
        return 0;
    };
    let trimmed = raw.split('[').next().unwrap_or(raw);
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return dt.timestamp_millis();
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return naive.and_utc().timestamp_millis();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capitalize_first_handles_cyrillic_and_ascii() {
        assert_eq!(capitalize_first("боевик"), "Боевик");
        assert_eq!(capitalize_first("short"), "Short");
        assert_eq!(capitalize_first("18+"), "18+");
        assert_eq!(capitalize_first(""), "");
    }

    #[test]
    fn parse_iso_datetime_handles_offset_and_naive_utc() {
        assert_eq!(
            parse_iso_datetime(Some("2025-01-15T12:30:45Z")),
            1_736_944_245_000
        );
        assert_eq!(
            parse_iso_datetime(Some("2025-01-15T12:30:45.123")),
            1_736_944_245_123
        );
        assert_eq!(
            parse_iso_datetime(Some("2025-01-15T15:30:45+03:00")),
            1_736_944_245_000
        );
        assert_eq!(parse_iso_datetime(None), 0);
        assert_eq!(parse_iso_datetime(Some("not-a-date")), 0);
    }

    #[test]
    fn manga_dto_maps_staff_genres_and_description() {
        let dto: TachiyomiMangaDto = serde_json::from_str(
            r#"{
                "id": "m1",
                "slug": "test-slug",
                "titles": [
                    {"lang": "EN", "content": "English Title"},
                    {"lang": "RU", "content": "Русское название"}
                ],
                "alternativeNames": [
                    {"lang": "JA", "content": "Alt 1"},
                    {"lang": "EN", "content": "Alt 2"}
                ],
                "localizations": [
                    {"lang": "RU", "description": "Описание манги."}
                ],
                "type": "MANHWA",
                "rating": "QUESTIONABLE",
                "status": "ONGOING",
                "formats": ["IN_COLOR", "WEBTOON"],
                "labels": [
                    {"rootId": "TEFCRUw6NQ", "slug": "action", "titles": [{"lang": "RU", "content": "боевик"}]}
                ],
                "mainStaff": [
                    {"roles": ["STORY_AND_ART"], "person": {"name": "Author A"}},
                    {"roles": ["ART"], "person": {"name": "Artist B"}}
                ],
                "cover": {"original": {"url": "https://cdn.senkuro.me/cover.jpg"}}
            }"#,
        )
        .unwrap();

        let manga = dto.into_smanga();
        assert_eq!(manga.url, "m1,,test-slug");
        assert_eq!(manga.title.as_deref(), Some("Русское название"));
        assert_eq!(manga.author.as_deref(), Some("Author A"));
        assert_eq!(manga.artist.as_deref(), Some("Author A, Artist B"));
        assert_eq!(manga.description.as_deref(), Some("Описание манги."));
        assert_eq!(
            manga.alt_titles,
            vec!["Alt 1".to_owned(), "Alt 2".to_owned()]
        );
        assert_eq!(
            manga.genre.as_deref(),
            Some("Манхва, 16+, В цвете, Вебтун, Боевик")
        );
        assert_eq!(manga.status, STATUS_ONGOING);
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://cdn.senkuro.me/cover.jpg")
        );
    }

    #[test]
    fn chapters_dto_formats_name_url_and_scanlator() {
        let dto: TachiyomiChaptersDto = serde_json::from_str(
            r#"{
                "chapters": [
                    {
                        "id": "ch1",
                        "slug": "c-1",
                        "teamIds": ["t1", "t2"],
                        "name": "Начало",
                        "number": "1.5",
                        "volume": "1",
                        "createdAt": "2025-01-15T12:30:45Z",
                        "updatedAt": null
                    },
                    {
                        "id": "ch2",
                        "slug": "c-2",
                        "teamIds": [],
                        "name": null,
                        "number": "extra",
                        "volume": "2",
                        "createdAt": null,
                        "updatedAt": null
                    }
                ],
                "teams": [
                    {"id": "t1", "name": "Team One"},
                    {"id": "t2", "name": "Team Two"}
                ]
            }"#,
        )
        .unwrap();

        let chapters = dto.into_chapters("m1,,test-slug");
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().name, "1. Глава 1.5 Начало");
        assert_eq!(chapters.first().unwrap().url, "m1,,test-slug,,ch1,,c-1");
        assert!((chapters.first().unwrap().chapter_number - 1.5).abs() < f32::EPSILON);
        assert_eq!(chapters.first().unwrap().date_upload, 1_736_944_245_000);
        assert_eq!(
            chapters.first().unwrap().scanlator.as_deref(),
            Some("Team One, Team Two")
        );

        assert_eq!(chapters.get(1).unwrap().name, "2. Глава extra ");
        assert!((chapters.get(1).unwrap().chapter_number - (-2.0)).abs() < f32::EPSILON);
        assert_eq!(chapters.get(1).unwrap().scanlator, None);
    }
}
