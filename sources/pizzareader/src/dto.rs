use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ResultsDto {
    #[serde(default)]
    pub comics: Vec<ComicDto>,
}

#[derive(Deserialize)]
pub(crate) struct ResultDto {
    #[serde(default)]
    pub comic: Option<ComicDto>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    #[serde(default)]
    pub chapter: Option<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<GenreDto>,
    #[serde(default, rename = "last_chapter")]
    pub last_chapter: Option<ChapterDto>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub thumbnail: String,
    #[serde(default)]
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(default)]
    pub chapter: Option<i64>,
    #[serde(default, rename = "full_title")]
    pub full_title: String,
    #[serde(default)]
    pub pages: Vec<String>,
    #[serde(default, rename = "published_on")]
    pub published_on: String,
    #[serde(default)]
    pub subchapter: Option<i64>,
    #[serde(default)]
    pub teams: Vec<Option<TeamDto>>,
    #[serde(default)]
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct TeamDto {
    #[serde(default)]
    pub name: String,
}
