use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(default)]
    pub data: Vec<SearchMangaItemDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchMangaItemDto {
    pub title: String,
    pub url: String,
    pub cover: String,
}
