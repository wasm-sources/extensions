use std::collections::HashSet;

use chrono::DateTime;
use ext_common::api::{
    ContentRating, ExtraInfo, MangaStats, ReadingMode, SChapter, SManga, SourceError,
    UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::filters::{russian_genre, type_label};

pub(crate) const MANGA_ID: &str = "mangaId";

#[derive(Deserialize)]
pub(crate) struct CatalogDto {
    pub(crate) manga: Vec<MangaDto>,
    pub(crate) has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct RelatedDto {
    pub(crate) similar: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: String,
    title: String,
    cover_url: Option<String>,
}

impl MangaDto {
    pub(crate) fn into_smanga(self, base: &Url) -> SManga {
        let thumbnail_url = self
            .cover_url
            .as_deref()
            .and_then(|url| base.join(url).ok())
            .map(Into::into);
        SManga {
            url: self.id,
            title: Some(self.title),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct DetailsDto {
    id: String,
    title: String,
    title_en: Option<String>,
    cover_url: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    genres: Vec<String>,
    #[serde(default)]
    themes: Vec<String>,
    status: String,
    team: Option<TranslationDto>,
    original_language: Option<String>,
    age_rating: Option<String>,
    rating_avg: Option<f64>,
    rating_count: Option<i32>,
    bookmarks_count: Option<i64>,
    year: Option<i32>,
}

impl DetailsDto {
    pub(crate) fn into_smanga(self, base: &Url, tags: Vec<TagDto>) -> SManga {
        let thumbnail_url = self
            .cover_url
            .as_deref()
            .and_then(|url| base.join(url).ok())
            .map(Into::into);
        let alt_titles = self
            .title_en
            .into_iter()
            .filter(|title| !title.is_empty())
            .collect();
        let author = self.author.filter(|value| !value.is_empty());
        let artist = self.artist.filter(|value| !value.is_empty());
        let description = self
            .description
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());

        let mut seen = HashSet::new();
        let mut genres = Vec::new();
        if let Some(lang) = self.original_language.as_deref()
            && let Some(label) = type_label(lang)
            && seen.insert(label.to_owned())
        {
            genres.push(label.to_owned());
        }
        let is_long_strip = self.themes.iter().any(|theme| theme == "Long Strip");
        for item in self.genres.into_iter().chain(self.themes) {
            let mapped = russian_genre(&item).map_or(item, str::to_owned);
            if seen.insert(mapped.clone()) {
                genres.push(mapped);
            }
        }
        for tag in tags {
            if seen.insert(tag.name.clone()) {
                genres.push(tag.name);
            }
        }

        let status = parse_status(&self.status, self.team.as_ref());
        let content_rating = match self.age_rating.as_deref() {
            Some("all" | "0" | "6") => Some(ContentRating::Everyone),
            Some("12") => Some(ContentRating::Teen),
            Some("16") => Some(ContentRating::Mature),
            Some("18") => Some(ContentRating::Adults),
            _ => None,
        };
        let rating = self
            .rating_avg
            .and_then(|value| rating_from_scale(value, 10.0, self.rating_count));
        let extra_info = self.year.map_or_else(Vec::new, |year| {
            vec![ExtraInfo {
                label: "Год выпуска".to_owned(),
                value: year.to_string(),
            }]
        });

        SManga {
            url: self.id,
            title: Some(self.title),
            thumbnail_url,
            author,
            artist,
            description,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            alt_titles,
            original_language: self.original_language,
            content_rating,
            rating,
            genres,
            extra_info,
            stats: MangaStats {
                followers: self.bookmarks_count,
                ..MangaStats::default()
            },
            reading_mode: is_long_strip.then_some(ReadingMode::LongStrip),
            ..SManga::default()
        }
    }
}

fn parse_status(status: &str, team: Option<&TranslationDto>) -> i32 {
    match status {
        "ongoing" => 1,
        "completed" => {
            if team.and_then(|item| item.translation_status.as_deref()) == Some("ongoing") {
                4
            } else {
                2
            }
        }
        "hiatus" | "paused" => 6,
        "dropped" => 5,
        _ => 0,
    }
}

#[derive(Deserialize)]
pub(crate) struct TranslationDto {
    translation_status: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TagsDto {
    pub(crate) tags: Vec<TagDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct TagDto {
    pub(crate) id: i32,
    #[serde(rename = "name_ru")]
    pub(crate) name: String,
    pub(crate) titles: Option<i32>,
}

#[derive(Deserialize)]
pub(crate) struct TeamsDto {
    pub(crate) teams: Vec<TeamDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct TeamDto {
    pub(crate) slug: String,
    pub(crate) name: String,
    pub(crate) titles: i32,
}

#[derive(Clone)]
pub(crate) struct FilterData {
    pub(crate) tags: Vec<TagDto>,
    pub(crate) teams: Vec<TeamDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub(crate) chapters: Vec<ChapterDto>,
    pub(crate) total: i32,
    #[serde(rename = "actual_lang")]
    pub(crate) language: Option<String>,
    #[serde(default)]
    pub(crate) branches: Vec<BranchDto>,
}

#[derive(Deserialize)]
pub(crate) struct BranchDto {
    pub(crate) id: i32,
    pub(crate) is_alt: bool,
    pub(crate) chapters: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    #[serde(rename = "chapter_num")]
    number_text: String,
    volume: Option<i32>,
    title: String,
    #[serde(rename = "scanlation_group")]
    team: Option<String>,
    published_at: String,
}

impl ChapterDto {
    pub(crate) fn number(&self) -> Result<f64, SourceError> {
        self.number_text
            .parse::<f64>()
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    pub(crate) fn into_schapter(self, manga_id: &str) -> Result<SChapter, SourceError> {
        let number = self.number()?;
        let chapter_number = self.number_text.parse::<f32>().unwrap_or(-1.0);
        let mut name = String::new();
        if let Some(volume) = self.volume {
            name.push_str("Том ");
            name.push_str(&volume.to_string());
            name.push(' ');
        }
        name.push_str("Глава ");
        name.push_str(&self.number_text);
        let redundant = self.title == format!("Глава {}", self.number_text)
            || self.title == format!("Chapter {}", self.number_text)
            || self.title == "Chapter None"
            || self.title == self.number_text;
        if !redundant {
            name.push_str(" - ");
            name.push_str(&self.title);
        }
        let mut memo = Map::new();
        memo.insert(MANGA_ID.to_owned(), Value::String(manga_id.to_owned()));
        let date_upload = DateTime::parse_from_rfc3339(self.published_at.trim())
            .ok()
            .map_or(0, |dt| dt.timestamp_millis());
        Ok(SChapter {
            url: self.id,
            name,
            chapter_number,
            date_upload,
            memo,
            volume: self.volume.map(|volume| volume.to_string()),
            number: Some(chapter_number_string(number)),
            scanlators: self.team.into_iter().collect(),
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub(crate) pages: Vec<String>,
}
