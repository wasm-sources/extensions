use serde::Deserialize;

#[derive(Deserialize)]
pub struct TitlesDto {
    pub data: TitleListDto,
}

#[derive(Deserialize)]
pub struct TitleListDto {
    pub items: Vec<TitleItemDto>,
    pub page: i32,
    #[serde(rename = "totalPages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub struct TitleItemDto {
    pub href: String,
    pub title: String,
    #[serde(default)]
    pub cover: Option<String>,
}

#[derive(Deserialize)]
pub struct TitleDto {
    pub url: String,
    pub title: String,
    #[serde(rename = "altTitles", default)]
    pub alt_titles: Vec<String>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(rename = "typeLabel", default)]
    pub type_label: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<NameDto>,
    #[serde(default)]
    pub authors: Vec<NameDto>,
    #[serde(default)]
    pub artists: Vec<NameDto>,
    #[serde(rename = "synopsisHtml", default)]
    pub synopsis_html: Option<String>,
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub struct NameDto {
    pub title: String,
}

#[derive(Deserialize)]
pub struct ChapterDto {
    pub id: String,
    pub number: f64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Deserialize)]
pub struct ReaderDto {
    #[serde(rename = "initialPages")]
    pub initial_pages: Vec<String>,
}
