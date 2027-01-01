use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicListDto {
    pub items: Vec<ComicDto>,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicDto {
    pub slug: String,
    pub title: String,
    pub cover: Option<CoverDto>,
    #[serde(rename = "type")]
    pub comic_type: Option<String>,
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub synopsis: Option<String>,
    #[serde(default)]
    pub alternative_titles: Vec<String>,
    pub rating_avg: Option<f64>,
    #[serde(default)]
    pub rating_count: i32,
}

impl ComicDto {
    pub(crate) fn cover_url(&self) -> Option<&str> {
        self.cover.as_ref().map(|cover| cover.url.as_str())
    }
}

#[derive(Deserialize)]
pub(crate) struct CoverDto {
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub items: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub slug: String,
    pub name: String,
    pub title: Option<String>,
    pub number: f32,
    pub published_at: Option<String>,
    pub locked: bool,
    #[serde(default)]
    pub price: i32,
    pub access: Option<String>,
    pub free_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct ErrorDto {
    pub code: Option<String>,
}
