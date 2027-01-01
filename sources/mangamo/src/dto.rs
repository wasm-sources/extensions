use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    pub id: i32,
    pub name: String,
    #[serde(rename = "name_lowercase")]
    pub name_lowercase: String,
    pub description: Option<String>,
    pub authors: Option<Vec<NamedDto>>,
    pub genres: Option<Vec<NamedDto>>,
    pub ongoing: Option<bool>,
    #[serde(rename = "releaseStatusTag")]
    pub release_status_tag: Option<String>,
    #[serde(rename = "titleArt")]
    pub title_art: Option<String>,
    pub enabled: Option<bool>,
    #[serde(rename = "onlyOnMangamo")]
    pub only_on_mangamo: Option<bool>,
    #[serde(rename = "onlyTransactional")]
    pub only_transactional: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct NamedDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesAccessDto {
    #[serde(rename = "maxFreeChapterNumber")]
    pub max_free_chapter_number: Option<f64>,
    #[serde(rename = "maxMeteredReadingChapterNumber")]
    pub max_metered_reading_chapter_number: Option<serde_json::Value>,
    #[serde(rename = "onlyTransactional")]
    pub only_transactional: Option<bool>,
}

impl SeriesAccessDto {
    pub(crate) fn max_metered_chapter_number(&self) -> Option<f32> {
        self.max_metered_reading_chapter_number
            .as_ref()
            .and_then(serde_json::Value::as_f64)
            .and_then(|value| value.to_string().parse().ok())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: i32,
    #[serde(rename = "seriesId")]
    pub series_id: i32,
    #[serde(rename = "chapterNumber")]
    pub chapter_number: Option<f32>,
    pub name: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: Option<i64>,
    pub enabled: Option<bool>,
    #[serde(rename = "alwaysFree")]
    pub always_free: Option<bool>,
    #[serde(rename = "onlyTransactional")]
    pub only_transactional: Option<bool>,
    #[serde(rename = "type")]
    pub chapter_type: Option<String>,
}

impl ChapterDto {
    pub(crate) fn is_volume(&self) -> bool {
        self.chapter_type.as_deref() == Some("volume")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UserDto {
    #[serde(rename = "isSubscribed")]
    pub is_subscribed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageDto {
    pub page_number: i32,
    pub uri: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignUpDto {
    pub local_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoginDto {
    pub access_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TokenDto {
    pub id_token: String,
}
