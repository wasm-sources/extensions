use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub struct Data<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub struct SearchResponse {
    pub data: Vec<BrowseComic>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct BrowseComic {
    pub default_thumbnail: String,
    pub slug: String,
    pub title: String,
}

#[derive(Clone, Deserialize)]
pub struct Metadata {
    pub genres: Vec<Name>,
    pub tags: Vec<Name>,
}

#[derive(Clone, Deserialize)]
pub struct Name {
    pub name: String,
    pub slug: String,
}

#[derive(Deserialize)]
pub struct Label {
    pub name: String,
}

#[derive(Deserialize)]
pub struct GenreEntry {
    pub md_genres: Label,
}

#[derive(Deserialize)]
pub struct ComicData {
    pub title: String,
    pub slug: String,
    pub default_thumbnail: String,
    pub status: i32,
    pub translation_completed: bool,
    pub artists: Vec<Label>,
    pub authors: Vec<Label>,
    pub desc: String,
    pub content_rating: String,
    pub country: String,
    pub md_comic_md_genres: Vec<GenreEntry>,
    pub md_titles: Option<Value>,
}

#[derive(Deserialize)]
pub struct ChapterList {
    pub data: Vec<ChapterDto>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub struct Pagination {
    pub last_page: i32,
}

#[derive(Deserialize)]
pub struct ChapterDto {
    pub hid: String,
    pub chap: String,
    pub vol: Option<String>,
    pub lang: String,
    pub title: Option<String>,
    pub created_at: String,
    pub group_name: Vec<String>,
}

#[derive(Deserialize)]
pub struct PageListData {
    pub chapter: ChapterImages,
}

#[derive(Deserialize)]
pub struct ChapterImages {
    pub images: Vec<ImageUrl>,
}

#[derive(Deserialize)]
pub struct ImageUrl {
    pub url: String,
}
