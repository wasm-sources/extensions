use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PagedResponse<T> {
    pub items: Vec<T>,
    pub page: i32,
    pub total_pages: i32,
}

impl<T> PagedResponse<T> {
    pub(crate) fn has_next_page(&self) -> bool {
        self.page < self.total_pages
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    pub slug: String,
    pub title: String,
    pub description: Option<String>,
    pub cover_image_url: Option<String>,
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<GenreWrapper>,
    #[serde(default)]
    pub tags: Vec<TagWrapper>,
}

#[derive(Deserialize)]
pub(crate) struct GenreWrapper {
    pub genre: NamedDto,
}

#[derive(Deserialize)]
pub(crate) struct TagWrapper {
    pub tag: NamedDto,
}

#[derive(Deserialize)]
pub(crate) struct NamedDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub number: f32,
    pub published_at: String,
    pub is_chapter_locked: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesResponse {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub index: i32,
    #[serde(rename = "imageUrl")]
    pub image_url: String,
}

impl SeriesDto {
    pub(crate) fn into_manga(self) -> SManga {
        let mut genres: Vec<String> = Vec::new();
        for name in self
            .genres
            .into_iter()
            .map(|wrapper| wrapper.genre.name)
            .chain(self.tags.into_iter().map(|wrapper| wrapper.tag.name))
        {
            if !genres.contains(&name) {
                genres.push(name);
            }
        }
        let status = match self.status.as_deref() {
            Some("ONGOING" | "CURRENT") => 1,
            Some("COMPLETED") => 2,
            _ => 0,
        };
        SManga {
            url: self.slug,
            title: Some(self.title),
            artist: None,
            author: None,
            description: self
                .description
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty()),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status,
            thumbnail_url: self.cover_image_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl ChapterDto {
    pub(crate) fn into_chapter(self, series: &str) -> SChapter {
        let mut memo = Map::new();
        memo.insert("series".to_owned(), Value::String(series.to_owned()));
        memo.insert("slug".to_owned(), Value::String(self.slug));
        SChapter {
            url: self.id,
            name: self.title,
            date_upload: parse_instant(&self.published_at),
            chapter_number: self.number,
            scanlator: None,
            memo,
            ..Default::default()
        }
    }
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |instant| instant.timestamp_millis())
}
