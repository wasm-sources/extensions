use chrono::{DateTime, NaiveDateTime};
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::markdown;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    pub id: String,
    title: String,
    content_kind: String,
    cover: Option<String>,
    status: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewsDto {
    pub id: String,
    #[serde(default)]
    pub view_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailsPageDto {
    pub data_details: DetailsDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailsDto {
    id: String,
    title: String,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    status: Option<String>,
    cover: Option<String>,
    alternative_title: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: String,
    number: f32,
    title: String,
    added_at: Option<String>,
    #[serde(default)]
    is_locked: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderPageDto {
    pub data_read: ReaderDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderDto {
    pub pages: Vec<String>,
    #[serde(default)]
    pub is_locked: bool,
}

impl MangaDto {
    pub(crate) fn is_novel(&self) -> bool {
        self.content_kind == "novel"
    }

    pub(crate) fn matches(&self, query: &str, status: Option<&str>, genre: Option<&str>) -> bool {
        self.title.to_lowercase().contains(&query.to_lowercase())
            && status.is_none_or(|wanted| {
                self.status
                    .as_deref()
                    .is_some_and(|value| value.to_lowercase() == wanted)
            })
            && genre.is_none_or(|wanted| {
                self.genres
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case(wanted))
            })
    }

    pub(crate) fn to_smanga(&self, base_url: &Url) -> SManga {
        SManga {
            url: format!("/manga/{}", self.id),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: resolve(base_url, self.cover.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..SManga::default()
        }
    }
}

impl DetailsDto {
    pub(crate) fn to_smanga(&self, base_url: &Url) -> SManga {
        SManga {
            url: format!("/manga/{}", self.id),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: resolve(base_url, self.cover.as_deref()),
            author: usable(self.author.as_deref()),
            artist: usable(self.artist.as_deref()),
            genre: (!self.genres.is_empty()).then(|| self.genres.join(", ")),
            status: match self.status.as_deref().map(str::to_lowercase).as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                _ => 0,
            },
            alt_titles: self.alternative_title.clone().into_iter().collect(),
            description: markdown::description(
                self.description.as_deref(),
                &self
                    .alternative_title
                    .as_deref()
                    .into_iter()
                    .collect::<Vec<_>>(),
            ),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_schapters(&self) -> Vec<SChapter> {
        self.chapters
            .iter()
            .rev()
            .map(ChapterDto::to_schapter)
            .collect()
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("/read/{}", self.id),
            name: if self.is_locked {
                format!("🔒 {}", self.title)
            } else {
                self.title.clone()
            },
            number: Some(self.number.to_string()),
            content_access: if self.is_locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: self.number,
            scanlator: None,
            date_upload: date_upload(self.added_at.as_deref()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn resolve(base_url: &Url, path: Option<&str>) -> Option<String> {
    let path = path?;
    base_url.join(path).ok().map(Into::into)
}

fn usable(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "N/A")
        .map(str::to_owned)
}

fn date_upload(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    if let Ok(date) = DateTime::parse_from_rfc3339(raw) {
        return date.timestamp_millis();
    }
    NaiveDateTime::parse_from_str(&raw.to_uppercase(), "%d-%m-%Y, %I:%M %p")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Url {
        Url::parse("https://mythtoons.org").expect("base")
    }

    #[test]
    fn iso_dates_win_and_the_old_format_falls_back_to_utc() {
        assert_eq!(
            date_upload(Some("2025-12-05T06:09:27.666Z")),
            1_764_914_967_666
        );
        assert_eq!(date_upload(Some("28-08-2025, 09:09 am")), 1_756_372_140_000);
        assert_eq!(date_upload(Some("not a date")), 0);
        assert_eq!(date_upload(None), 0);
    }

    #[test]
    fn chapter_urls_and_locked_names_follow_the_original() {
        let dto: ChapterDto = serde_json::from_value(json!({
            "id": "series-ch2",
            "number": 2,
            "title": "Chapter 2",
            "addedAt": "2025-12-04T17:59:16.124Z",
            "isLocked": false
        }))
        .expect("chapter");
        let chapter = dto.to_schapter();
        assert_eq!(chapter.url, "/read/series-ch2");
        assert_eq!(chapter.name, "Chapter 2");
        assert_eq!(chapter.date_upload, 1_764_871_156_124);

        let locked: ChapterDto = serde_json::from_value(json!({
            "id": "series-ch3",
            "number": 3,
            "title": "The End",
            "isLocked": true
        }))
        .expect("chapter");
        assert_eq!(locked.to_schapter().name, "🔒 The End");
    }

    #[test]
    fn details_build_cover_author_and_genres() {
        let dto: DetailsDto = serde_json::from_value(json!({
            "id": "some-series",
            "title": " Some Series ",
            "author": "N/A",
            "artist": " ",
            "status": "Hiatus",
            "cover": "/api/cover/some-series/cover",
            "genres": ["BL", "Drama"]
        }))
        .expect("details");
        let manga = dto.to_smanga(&base());
        assert_eq!(manga.url, "/manga/some-series");
        assert_eq!(manga.title.as_deref(), Some("Some Series"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://mythtoons.org/api/cover/some-series/cover")
        );
        assert_eq!(manga.author, None);
        assert_eq!(manga.artist, None);
        assert_eq!(manga.genre.as_deref(), Some("BL, Drama"));
        assert_eq!(manga.status, 6);
    }

    #[test]
    fn search_matching_ignores_case_and_handles_novels() {
        let dto: MangaDto = serde_json::from_value(json!({
            "id": "x",
            "title": "Instant X Love",
            "contentKind": "manga",
            "status": "Ongoing",
            "genres": ["Age Gap"]
        }))
        .expect("manga");
        assert!(dto.matches("love", None, None));
        assert!(dto.matches("", Some("ongoing"), Some("age gap")));
        assert!(!dto.matches("hate", None, None));
        assert!(!dto.matches("", Some("completed"), None));
        assert!(!dto.is_novel());
        let novel: MangaDto = serde_json::from_value(json!({
            "id": "y",
            "title": "T",
            "contentKind": "novel"
        }))
        .expect("novel");
        assert!(novel.is_novel());
    }
}
