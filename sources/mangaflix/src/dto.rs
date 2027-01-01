use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct BrowseResponse {
    #[serde(default)]
    pub data: Vec<BrowseSection>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseSection {
    pub key: String,
    #[serde(default)]
    pub items: Option<Value>,
}

#[derive(Deserialize)]
pub(crate) struct LatestResponse {
    #[serde(default)]
    pub data: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    pub data: SearchData,
}

#[derive(Deserialize)]
pub(crate) struct SearchData {
    #[serde(default)]
    pub works: Vec<SearchMangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchMangaDto {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub poster: Option<PosterDto>,
    #[serde(default)]
    pub genres: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenreResponse {
    #[serde(default)]
    pub data: Vec<MangaDto>,
    pub metadata: Option<MetadataDto>,
}

#[derive(Deserialize)]
pub(crate) struct MetadataDto {
    #[serde(default)]
    pub total: i64,
}

#[derive(Deserialize)]
pub(crate) struct GenreListResponse {
    #[serde(default)]
    pub data: Vec<GenreItemDto>,
}

#[derive(Deserialize)]
pub(crate) struct GenreItemDto {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub poster: Option<PosterDto>,
    #[serde(default)]
    pub genres: Vec<GenreDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsResponse {
    pub data: MangaDetailsDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsDto {
    pub name: String,
    pub description: Option<String>,
    pub poster: Option<PosterDto>,
    #[serde(default)]
    pub genres: Vec<GenreDto>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: Option<String>,
    #[serde(default)]
    pub number: String,
    pub iso_date: Option<String>,
    #[serde(default)]
    pub owners: Vec<OwnerDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailsResponse {
    pub data: ChapterDetailsDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailsDto {
    #[serde(default)]
    pub images: Vec<ImageDto>,
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    pub default_url: String,
}

#[derive(Deserialize)]
pub(crate) struct OwnerDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct PosterDto {
    pub default_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
}

pub(crate) fn blank_manga(url: String) -> SManga {
    SManga {
        url,
        title: None,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn join_names(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| names.join(", "))
}

impl MangaDto {
    pub(crate) fn into_manga(self) -> SManga {
        SManga {
            title: Some(self.name),
            thumbnail_url: self.poster.and_then(|poster| poster.default_url),
            description: self.description,
            genre: join_names(
                &self
                    .genres
                    .into_iter()
                    .map(|genre| genre.name)
                    .collect::<Vec<_>>(),
            ),
            ..blank_manga(format!("/br/manga/{}", self.id))
        }
    }
}

impl SearchMangaDto {
    pub(crate) fn into_manga(self, genres: &[(String, String)]) -> SManga {
        let names: Vec<String> = self
            .genres
            .iter()
            .filter_map(|id| genres.iter().find(|(_, known)| known == id))
            .map(|(name, _)| name.clone())
            .collect();
        SManga {
            title: Some(self.name),
            thumbnail_url: self.poster.and_then(|poster| poster.default_url),
            description: self.description,
            genre: join_names(&names),
            ..blank_manga(format!("/br/manga/{}", self.id))
        }
    }
}

impl ChapterDto {
    pub(crate) fn into_chapter(self) -> SChapter {
        let name = self
            .name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("Capítulo {}", self.number));
        let owners: Vec<String> = self.owners.into_iter().map(|owner| owner.name).collect();
        SChapter {
            url: format!("/br/manga/{}", self.id),
            name,
            date_upload: super::parse_chapter_date(self.iso_date.as_deref()),
            chapter_number: self.number.parse::<f32>().unwrap_or(0.0),
            scanlator: join_names(&owners),
            memo: Map::new(),
            ..Default::default()
        }
    }
}
