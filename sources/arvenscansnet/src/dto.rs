use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markdown::MarkdownDescription;

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct PagedDto<T> {
    pub data: Vec<T>,
    pub meta: MetaDto,
}

#[derive(Deserialize)]
pub(crate) struct MetaDto {
    #[serde(rename = "current_page")]
    pub current_page: i32,
    #[serde(rename = "total_pages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct WorkDto {
    id: String,
    slug: String,
    title: String,
    #[serde(rename = "cover_url")]
    cover_url: Option<String>,
    author: Option<String>,
    status: Option<String>,
    description: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(rename = "alt_titles", default)]
    alt_titles: Vec<String>,
    genres: Option<Vec<GenreDto>>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct GenreDto {
    pub slug: String,
    #[serde(rename = "name_en")]
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    #[serde(rename = "chapter_number")]
    number: f64,
    title: String,
    pub coins: i32,
    #[serde(rename = "created_at")]
    created_at: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    pub images: Vec<String>,
}

impl WorkDto {
    fn genre_names(&self, details_genres: Option<&[GenreDto]>) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let genres = details_genres.or(self.genres.as_deref()).unwrap_or(&[]);
        for name in genres
            .iter()
            .map(|genre| genre.name.clone())
            .chain(self.tags.iter().cloned())
        {
            let key = name.to_lowercase();
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            names.push(name);
        }
        names
    }

    pub(crate) fn to_smanga(&self, api_url: &str, details_genres: Option<&[GenreDto]>) -> SManga {
        let names = self.genre_names(details_genres);
        let mut description = MarkdownDescription::default();
        description.description(self.description.as_deref());
        description.alt_titles(&self.alt_titles, "Also known as");
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::from(self.slug.clone()));
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_url
                .as_ref()
                .map(|cover| format!("{api_url}{cover}")),
            author: self
                .author
                .clone()
                .filter(|author| !author.trim().is_empty()),
            artist: None,
            description: description.build(),
            alt_titles: self.alt_titles.clone(),
            genres: names.clone(),
            genre: (!names.is_empty()).then(|| names.join(", ")),
            status: match self
                .status
                .as_deref()
                .unwrap_or_default()
                .to_lowercase()
                .as_str()
            {
                "ongoing" => 1,
                "completed" => 2,
                "hiatus" => 6,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo,
            ..Default::default()
        }
    }
}

impl ChapterDto {
    fn chapter_name(&self) -> String {
        let number = format!("{}", self.number);
        let number = number.strip_suffix(".0").unwrap_or(&number);
        let mut name = String::new();
        name.push_str("Chapter ");
        name.push_str(number);
        let title = self.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if !title.is_empty() {
            name.push_str(" — ");
            name.push_str(&title);
        }
        name
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    pub(crate) fn to_schapter(&self) -> SChapter {
        SChapter {
            url: self.id.clone(),
            name: self.chapter_name(),
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            content_access: if self.coins > 0 {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: self.number as f32,
            date_upload: chrono::DateTime::parse_from_rfc3339(&self.created_at)
                .map_or(0, |date| date.timestamp_millis()),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}
