use serde::Deserialize;

#[derive(Deserialize)]
pub struct CatalogDto {
    pub items: Vec<MangaDto>,
    pub has_more: bool,
    pub sections: SectionsDto,
}

#[derive(Deserialize)]
pub struct SectionsDto {
    pub trending: TrendingDto,
}

#[derive(Deserialize)]
pub struct TrendingDto {
    pub all: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub struct MangaDto {
    pub slug: String,
    pub title: String,
    pub cover: Option<String>,
}
