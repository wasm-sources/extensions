use serde::Deserialize;

#[derive(Deserialize)]
pub struct MangaListDto {
    pub resultados: Vec<MangaEntry>,
    pub page: i32,
    #[serde(rename = "total_pages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub struct MangaEntry {
    pub slug: String,
    pub titulo: String,
    pub portada: Option<String>,
    #[serde(rename = "fecha_publicacion")]
    pub fecha_publicacion: Option<String>,
}
