use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub images: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
    pub slug: String,
}
