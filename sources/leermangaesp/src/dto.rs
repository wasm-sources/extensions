use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    pub resultados: Vec<MangaEntry>,
    pub page: i32,
    #[serde(rename = "total_pages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaEntry {
    pub slug: String,
    pub titulo: String,
    pub portada: Option<String>,
    #[serde(default)]
    pub tipo: Option<String>,
    #[serde(default)]
    pub demografia: Option<String>,
    #[serde(default)]
    pub generos: Option<Vec<String>>,
    #[serde(rename = "fecha_publicacion")]
    pub fecha_publicacion: Option<String>,
}
