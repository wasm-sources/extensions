use serde::Deserialize;

#[derive(Deserialize)]
pub struct ChapterDto {
    pub images: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub struct GenreDto {
    pub name: String,
    pub slug: String,
}
