use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manga {
    pub title: String,
    pub slug: String,
    pub description: Option<String>,
    pub status: Option<String>,
    pub cover_image: Option<String>,
    pub chapters: Option<Vec<Chapter>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    pub id: String,
    pub title: String,
    #[serde(rename = "chapterNumber")]
    pub number: Option<f32>,
    pub created_at: Option<String>,
    pub pages: Option<Vec<Page>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub image_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MangaList {
    pub data: Vec<Manga>,
}
