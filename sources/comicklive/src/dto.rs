use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    pub data: Vec<BrowseComic>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseComic {
    pub default_thumbnail: String,
    pub slug: String,
    pub title: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Metadata {
    pub genres: Vec<Name>,
    pub tags: Vec<Name>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Name {
    pub name: String,
    pub slug: String,
}

#[derive(Deserialize)]
pub(crate) struct Label {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct GenreEntry {
    pub md_genres: Label,
}

#[derive(Deserialize)]
pub(crate) struct ComicData {
    pub title: String,
    pub slug: String,
    #[serde(default)]
    pub default_thumbnail: Option<String>,
    pub status: i32,
    pub translation_completed: bool,
    #[serde(default)]
    pub artists: Vec<Label>,
    #[serde(default)]
    pub authors: Vec<Label>,
    #[serde(default, rename = "parsed")]
    pub description_html: Option<String>,
    #[serde(default)]
    pub content_rating: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default, rename = "demographic_name")]
    pub demographic: Option<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default, rename = "bayesian_rating")]
    pub rating: Option<String>,
    #[serde(default)]
    pub rating_count: i32,
    #[serde(default, rename = "user_follow_count")]
    pub followers: i64,
    #[serde(default)]
    pub anime: Option<Value>,
    #[serde(default)]
    pub links: Option<Value>,
    #[serde(default, rename = "mu_comics")]
    pub manga_updates: Option<MangaUpdatesData>,
    #[serde(default)]
    pub md_comic_md_genres: Vec<GenreEntry>,
    #[serde(default)]
    pub md_titles: Option<Value>,
}

#[derive(Deserialize)]
pub(crate) struct MangaUpdatesData {
    #[serde(default, rename = "mu_comic_publishers")]
    pub publishers: Vec<PublisherEntry>,
}

#[derive(Deserialize)]
pub(crate) struct PublisherEntry {
    #[serde(rename = "mu_publishers")]
    pub publisher: PublisherTitle,
}

#[derive(Deserialize)]
pub(crate) struct PublisherTitle {
    pub title: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    pub data: Vec<ChapterDto>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct Pagination {
    pub last_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub hid: String,
    pub chap: String,
    pub vol: Option<String>,
    pub lang: String,
    pub title: Option<String>,
    pub created_at: String,
    pub group_name: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct PageListData {
    pub chapter: ChapterImages,
}

#[derive(Deserialize)]
pub(crate) struct ChapterImages {
    pub images: Vec<ImageUrl>,
}

#[derive(Deserialize)]
pub(crate) struct ImageUrl {
    pub url: String,
}
