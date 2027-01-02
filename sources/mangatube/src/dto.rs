use std::collections::HashSet;

use chrono::{Local, NaiveDateTime, TimeZone};
use ext_common::api::{SChapter, SManga};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;

const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

#[derive(Deserialize)]
pub(crate) struct Challenge {
    #[serde(rename = "tk")]
    pub(crate) token: String,
    #[serde(rename = "d")]
    pub(crate) difficulty: u32,
}

#[derive(Deserialize)]
pub(crate) struct QuickSearchResponse {
    #[serde(default)]
    data: Vec<MangaDto>,
}

impl QuickSearchResponse {
    pub(crate) fn into_mangas(self) -> Vec<SManga> {
        self.data.into_iter().map(MangaDto::into_smanga).collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct LatestUpdatesResponse {
    data: LatestUpdatesData,
}

impl LatestUpdatesResponse {
    pub(crate) fn into_mangas(self) -> Vec<SManga> {
        let mut seen = HashSet::new();
        self.data
            .published
            .into_iter()
            .map(|entry| entry.manga.into_smanga())
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect()
    }
}

#[derive(Deserialize)]
struct LatestUpdatesData {
    #[serde(default)]
    published: Vec<LatestUpdatesEntry>,
}

#[derive(Deserialize)]
struct LatestUpdatesEntry {
    manga: MangaDto,
}

#[derive(Deserialize)]
pub(crate) struct TopMangaResponse {
    data: TopMangaData,
}

impl TopMangaResponse {
    pub(crate) fn into_mangas(self) -> Vec<SManga> {
        self.data
            .manga
            .into_iter()
            .map(MangaDto::into_smanga)
            .collect()
    }
}

#[derive(Deserialize)]
struct TopMangaData {
    #[serde(default)]
    manga: Vec<MangaDto>,
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    cover: String,
    url: String,
}

impl MangaDto {
    fn into_smanga(self) -> SManga {
        SManga {
            url: self.url,
            title: Some(self.title),
            thumbnail_url: Some(self.cover),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsResponse {
    data: MangaDetailsData,
}

impl MangaDetailsResponse {
    pub(crate) fn into_smanga(self) -> SManga {
        self.data.manga.into_smanga()
    }
}

#[derive(Deserialize)]
struct MangaDetailsData {
    manga: MangaDetailsManga,
}

#[derive(Deserialize)]
struct MangaDetailsManga {
    title: String,
    #[serde(default)]
    description: String,
    cover: String,
    url: String,
    status: i32,
    #[serde(default)]
    author: Vec<MangaDetailsPerson>,
    #[serde(default)]
    artist: Vec<MangaDetailsPerson>,
}

impl MangaDetailsManga {
    fn into_smanga(self) -> SManga {
        let mut markdown = MarkdownDescription::default();
        markdown.description_text(&self.description);
        let artist = self
            .artist
            .into_iter()
            .map(|person| person.name)
            .collect::<Vec<_>>()
            .join(", ");
        let author = self
            .author
            .into_iter()
            .map(|person| person.name)
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: self.url,
            title: Some(self.title),
            thumbnail_url: Some(self.cover),
            artist: Some(artist),
            author: Some(author),
            status: match self.status {
                0 => 1,
                1 => 6,
                2 => 3,
                3 => 5,
                4 => 2,
                _ => 0,
            },
            description: markdown.build(),
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct MangaDetailsPerson {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangaChaptersResponse {
    data: MangaChaptersData,
}

impl MangaChaptersResponse {
    pub(crate) fn into_chapters(self, slug: &str) -> Vec<SChapter> {
        self.data
            .chapters
            .into_iter()
            .map(|chapter| chapter.into_schapter(slug))
            .collect()
    }
}

#[derive(Deserialize)]
struct MangaChaptersData {
    #[serde(default)]
    chapters: Vec<MangaChapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaChapter {
    id: i64,
    number: f64,
    sub_number: f64,
    volume: f64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    published_at: String,
}

fn format_number(value: f64) -> String {
    let text = value.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn parse_date_time(raw: &str) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, DATE_FORMAT) else {
        return 0;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

impl MangaChapter {
    fn into_schapter(self, slug: &str) -> SChapter {
        let mut name = String::new();
        if self.volume > 0.0 {
            name.push_str("Vol. ");
            name.push_str(&format_number(self.volume));
            name.push(' ');
        }
        name.push_str("Ch. ");
        name.push_str(&format_number(self.number));
        if self.sub_number > 0.0 {
            name.push('.');
            name.push_str(&format_number(self.sub_number));
        }
        if !self.name.is_empty() {
            name.push_str(" - ");
            name.push_str(&self.name);
        }
        SChapter {
            url: format!("/api/manga/{slug}/chapter/{}", self.id),
            name,
            date_upload: parse_date_time(&self.published_at),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailsResponse {
    data: ChapterDetailsData,
}

impl ChapterDetailsResponse {
    pub(crate) fn into_pages(self) -> Vec<ChapterPage> {
        self.data.chapter.pages
    }
}

#[derive(Deserialize)]
struct ChapterDetailsData {
    chapter: ChapterDetails,
}

#[derive(Deserialize)]
struct ChapterDetails {
    #[serde(default)]
    pages: Vec<ChapterPage>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPage {
    #[serde(default)]
    url: String,
    #[serde(default, rename = "alt_source")]
    alt_source: String,
    pub(crate) page: i32,
}

impl ChapterPage {
    pub(crate) fn image_url(self) -> String {
        if self.url.is_empty() {
            self.alt_source
        } else {
            self.url
        }
    }
}
