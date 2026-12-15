use serde::Deserialize;

#[derive(Deserialize)]
pub struct SearchResponse {
    #[serde(default)]
    pub data: Vec<SearchMangaItemDto>,
}

#[derive(Deserialize)]
pub struct SearchMangaItemDto {
    pub title: String,
    pub url: String,
    pub cover: String,
}
