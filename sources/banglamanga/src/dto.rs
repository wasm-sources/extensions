use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub slug: String,
    #[serde(rename = "title_bn")]
    pub title_bn: String,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub status: Option<String>,
    #[serde(rename = "synopsis_bn")]
    pub synopsis_bn: Option<String>,
    #[serde(rename = "cover_url")]
    pub cover_url: Option<String>,
    pub genres: Option<Vec<String>>,
    pub chapters: Option<Vec<ChapterDto>>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub id: String,
    pub number: f64,
    #[serde(rename = "title_bn")]
    pub title_bn: String,
    #[serde(rename = "publish_at")]
    pub publish_at: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    pub pages: Option<Vec<ChapterPageDto>>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    pub url: String,
}
