use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangasListDto {
    pub projects: Vec<MangaDto>,
    pub pagination: PaginationDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PaginationDto {
    pub has_next_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatestMangas {
    pub last_updates: Vec<MangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    pub id: String,
    pub title: String,
    #[serde(rename = "cover_image")]
    pub thumbnail: String,
    #[serde(rename = "link")]
    pub slug: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetailsDto {
    pub title: String,
    #[serde(rename = "alt_titles", default)]
    pub alt_titles: Vec<String>,
    #[serde(rename = "cover_image")]
    pub thumbnail: String,
    #[serde(default)]
    pub status: String,
    pub synopsis: String,
    #[serde(default)]
    pub genders: Vec<NamedValue>,
    #[serde(default)]
    pub artists: Vec<NamedValue>,
    #[serde(default)]
    pub authors: Vec<NamedValue>,
    pub is_upcoming: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct NamedValue {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct VolumeChapterDto {
    #[serde(rename = "groups")]
    pub volumes: Vec<ChapterListDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "title")]
    pub number: f32,
    #[serde(rename = "created_at")]
    pub created_at: String,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub pages: Vec<ImageDto>,
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    #[serde(rename = "photo")]
    pub src: String,
}
