use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct CatalogDto {
    pub items: Vec<MangaDto>,
    pub has_more: bool,
    pub sections: SectionsDto,
}

#[derive(Deserialize)]
pub(crate) struct SectionsDto {
    pub trending: TrendingDto,
}

#[derive(Deserialize)]
pub(crate) struct TrendingDto {
    pub all: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub slug: String,
    pub title: String,
    pub cover: Option<String>,
}
