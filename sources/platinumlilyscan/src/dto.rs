use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub title: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "coverUrl", default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<SeriesGenreDto>>,
    #[serde(default)]
    pub chapters: Option<Vec<ChapterDto>>,
    #[serde(rename = "_count", default)]
    pub count: Option<CountDto>,
    #[serde(rename = "updatedAt", default)]
    pub updated_at: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(rename = "contentRating", default)]
    pub content_rating: Option<String>,
    #[serde(rename = "altTitles", default)]
    pub alt_titles: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesGenreDto {
    #[serde(default)]
    pub genre: Option<GenreDto>,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct CountDto {
    #[serde(default)]
    pub bookmarks: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_number")]
    pub number: f32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(rename = "publishedAt", default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub pages: Option<Vec<PageDto>>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "imageUrl")]
    pub image_url: String,
}

fn default_number() -> f32 {
    -1.0
}

impl SeriesDto {
    pub(crate) fn bookmark_count(&self) -> i32 {
        self.count.as_ref().map_or(0, |count| count.bookmarks)
    }

    pub(crate) fn updated_at_millis(&self) -> i64 {
        self.updated_at.as_deref().map_or(0, parse_instant)
    }

    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self
                .cover_url
                .as_ref()
                .map(|cover| format!("{base_url}{cover}")),
            description: self.description.clone(),
            genre: self.genres.as_ref().map(|genres| {
                genres
                    .iter()
                    .filter_map(|genre| genre.genre.as_ref().map(|genre| genre.name.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            status: status_code(self.status.as_deref()),
            author: self.author.clone(),
            artist: self.artist.clone(),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn has_genre(&self, genre_name: &str) -> bool {
        self.genres.as_ref().is_some_and(|genres| {
            genres.iter().any(|genre| {
                genre
                    .genre
                    .as_ref()
                    .is_some_and(|genre| genre.name.eq_ignore_ascii_case(genre_name))
            })
        })
    }

    pub(crate) fn matches_query(&self, query: &str) -> bool {
        let lowered = query.to_lowercase();
        self.title.to_lowercase().contains(&lowered)
            || self
                .alt_titles
                .as_ref()
                .is_some_and(|titles| titles.to_lowercase().contains(&lowered))
    }

    pub(crate) fn matches(
        &self,
        kind: Option<&str>,
        status: Option<&str>,
        rating: Option<&str>,
        genre: Option<&str>,
    ) -> bool {
        let match_kind = kind.is_none_or(|kind| self.kind.as_deref() == Some(kind));
        let match_status = status.is_none_or(|status| self.status.as_deref() == Some(status));
        let match_rating =
            rating.is_none_or(|rating| self.content_rating.as_deref() == Some(rating));
        let match_genre = genre.is_none_or(|genre| self.has_genre(genre));
        match_kind && match_status && match_rating && match_genre
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, series_slug: &str) -> SChapter {
        let number = self.number.to_string();
        let number = number.strip_suffix(".0").unwrap_or(&number);
        let mut name = format!("Capítulo {number}");
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!("{series_slug}#{}", self.id),
            name,
            chapter_number: self.number,
            number: (self.number >= 0.0 && self.number.is_finite())
                .then(|| ext_common::metadata::chapter_number_string(f64::from(self.number))),
            scanlator: None,
            date_upload: self.published_at.as_deref().map_or(0, parse_instant),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn parse_instant(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ONGOING") => STATUS_ONGOING,
        Some("COMPLETED") => STATUS_COMPLETED,
        Some("HIATUS") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(json: &str) -> SeriesDto {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn manga_maps_the_series_fields() {
        let dto = series(
            r#"{
                "title": "  Please Bully Me  ",
                "slug": "please-bully-me",
                "coverUrl": "/uploads/covers/a.jpg",
                "description": "Desc",
                "author": " Chise",
                "artist": "Mo Xian She",
                "genres": [{"genre": {"name": "Yuri"}}, {"genre": null}, {"genre": {"name": "Romance"}}],
                "status": "ONGOING",
                "type": "MANHWA",
                "contentRating": "NSFW",
                "altTitles": "[\"Alt One\"]"
            }"#,
        );
        let manga = dto.to_smanga("https://platinumlilyscan.com");
        assert_eq!(manga.url, "please-bully-me");
        assert_eq!(manga.title.as_deref(), Some("Please Bully Me"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://platinumlilyscan.com/uploads/covers/a.jpg")
        );
        assert_eq!(manga.author.as_deref(), Some(" Chise"));
        assert_eq!(manga.genre.as_deref(), Some("Yuri, Romance"));
        assert_eq!(manga.status, STATUS_ONGOING);
        assert!(manga.initialized);
    }

    #[test]
    fn filters_match_case_insensitively() {
        let dto = series(
            r#"{"title":"T","slug":"s","status":"COMPLETED","type":"MANGA",
                "contentRating":"SAFE","genres":[{"genre":{"name":"Acción"}}]}"#,
        );
        assert!(dto.matches(
            Some("MANGA"),
            Some("COMPLETED"),
            Some("SAFE"),
            Some("acción")
        ));
        assert!(!dto.matches(Some("MANHWA"), None, None, None));
        assert!(dto.matches(None, None, None, None));
        assert!(dto.matches_query("t"));
        assert!(!dto.matches_query("zzz"));
    }

    #[test]
    fn chapters_are_named_from_number_and_title() {
        let dto: ChapterDto = serde_json::from_str(
            r#"{"id":"abc","number":139,"title":"La villana","publishedAt":"2026-12-04T02:13:09.031Z"}"#,
        )
        .unwrap();
        let chapter = dto.to_schapter("slug");
        assert_eq!(chapter.name, "Capítulo 139 - La villana");
        assert_eq!(chapter.url, "slug#abc");
        assert_eq!(chapter.date_upload, 1_796_350_389_031);

        let plain: ChapterDto = serde_json::from_str(r#"{"id":"x","number":2.5}"#).unwrap();
        assert_eq!(plain.to_schapter("s").name, "Capítulo 2.5");

        let empty: ChapterDto = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.number, -1.0);
        assert_eq!(empty.id, "");
    }
}
