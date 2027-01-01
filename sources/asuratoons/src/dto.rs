use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

use crate::markdown::Description;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowseDto {
    pub manga: Vec<MangaDto>,
    current_page: i32,
    total_pages: i32,
}

impl BrowseDto {
    #[must_use]
    pub(crate) const fn has_next_page(&self) -> bool {
        self.current_page < self.total_pages
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchDto {
    pub manga: Vec<MangaDto>,
    page: i32,
    total_pages: i32,
}

impl SearchDto {
    #[must_use]
    pub(crate) const fn has_next_page(&self) -> bool {
        self.page < self.total_pages
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    title: String,
    slug: String,
    cover_image: Option<String>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaPageDto {
    pub manga: MangaDetailsDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetailsDto {
    title: String,
    slug: String,
    alternative_name: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    cover_image: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
    description: Option<String>,
    pub chapters: Vec<ChapterDto>,
}

impl MangaDetailsDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = Description::default();
        description.description(self.description.as_deref());
        description.alt_titles(
            self.alternative_name
                .as_deref()
                .map_or_else(Vec::new, |name| name.split(", ").collect::<Vec<_>>()),
        );
        let genre = self.genres.join(", ");
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone(),
            author: self.author.clone().filter(|author| !author.is_empty()),
            artist: self.artist.clone().filter(|artist| !artist.is_empty()),
            genres: self.genres.clone(),
            alt_titles: self
                .alternative_name
                .as_deref()
                .into_iter()
                .flat_map(|v| v.split(", ").map(str::to_owned))
                .collect(),
            description: description.build(),
            genre: (!genre.is_empty()).then_some(genre),
            status: match self.status.as_deref().map(str::to_lowercase).as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                Some("cancelled") => 5,
                _ => 0,
            },
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    slug: String,
    title: String,
    chapter_number: Option<String>,
    created_at: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let mut chapter = SChapter {
            url: format!("/chapter/{}", self.slug),
            number: self
                .chapter_number
                .as_deref()
                .and_then(|v| v.parse().ok())
                .map(ext_common::metadata::chapter_number_string),
            name: self.title.clone(),
            date_upload: self.created_at.as_deref().map_or(0, parse_instant),
            ..SChapter::default()
        };
        if let Some(number) = self
            .chapter_number
            .as_deref()
            .and_then(|number| number.parse::<f32>().ok())
        {
            chapter.chapter_number = number;
        }
        chapter
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    pub chapter: ChapterImagesDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterImagesDto {
    pub images: Vec<String>,
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_follow_the_offset() -> Result<(), serde_json::Error> {
        let chapter: ChapterDto = serde_json::from_str(
            r#"{"slug":"all-or-nothing-chapter-11","title":"Chapter 11","chapterNumber":"11","createdAt":"2026-12-05T18:28:08.237+00:00"}"#,
        )?;
        let schapter = chapter.to_schapter();
        assert_eq!(schapter.url, "/chapter/all-or-nothing-chapter-11");
        assert_eq!(schapter.name, "Chapter 11");
        assert!((schapter.chapter_number - 11.0).abs() < f32::EPSILON);
        assert_eq!(schapter.date_upload, 1_796_495_288_237);
        Ok(())
    }

    #[test]
    fn chapters_without_a_number_keep_the_default() -> Result<(), serde_json::Error> {
        let chapter: ChapterDto =
            serde_json::from_str(r#"{"slug":"x","title":"Extra","chapterNumber":null}"#)?;
        let schapter = chapter.to_schapter();
        assert!((schapter.chapter_number + 1.0).abs() < f32::EPSILON);
        assert_eq!(schapter.date_upload, 0);
        Ok(())
    }

    #[test]
    fn details_map_status_genres_and_alternative_names() -> Result<(), serde_json::Error> {
        let page: MangaPageDto = serde_json::from_str(
            r#"{"manga":{"title":"All or nothing","slug":"all-or-nothing","alternativeName":"못먹어도","author":"","artist":"","coverImage":"https://x.test/c.webp","genres":["Adult","Mature"],"status":"Ongoing","description":"Summary","chapters":[]}}"#,
        )?;
        let manga = page.manga.to_smanga();
        assert_eq!(manga.url, "all-or-nothing");
        assert_eq!(manga.author, None);
        assert_eq!(manga.artist, None);
        assert_eq!(manga.genre.as_deref(), Some("Adult, Mature"));
        assert_eq!(manga.status, 1);
        assert_eq!(
            manga.description.as_deref(),
            Some("Summary\n\n**Alternative Names:**\n- 못먹어도")
        );
        Ok(())
    }

    #[test]
    fn empty_genres_stay_null() -> Result<(), serde_json::Error> {
        let page: MangaPageDto = serde_json::from_str(
            r#"{"manga":{"title":"t","slug":"s","genres":[],"chapters":[]}}"#,
        )?;
        let manga = page.manga.to_smanga();
        assert_eq!(manga.genre, None);
        assert_eq!(manga.status, 0);
        assert_eq!(manga.description, None);
        Ok(())
    }
}
