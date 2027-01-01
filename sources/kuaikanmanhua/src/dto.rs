use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct WebSearchPayload {
    #[serde(default)]
    pub data: Vec<WebSearchData>,
}

#[derive(Deserialize)]
pub(crate) struct WebSearchData {
    #[serde(rename = "dataList", default)]
    pub data_list: Vec<WebManga>,
}

#[derive(Deserialize)]
pub(crate) struct WebManga {
    pub id: i64,
    pub title: String,
    pub vertical_image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct ApiSearchResponse {
    pub data: Option<ApiSearchData>,
}

#[derive(Deserialize)]
pub(crate) struct ApiSearchData {
    pub hit: Option<Vec<ApiManga>>,
    #[serde(default = "default_since")]
    pub since: i64,
}

fn default_since() -> i64 {
    -1
}

#[derive(Deserialize)]
pub(crate) struct ApiManga {
    pub id: i64,
    pub title: String,
    pub vertical_image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct WebMangaPayload {
    #[serde(default)]
    pub data: Vec<WebMangaData>,
}

#[derive(Deserialize)]
pub(crate) struct WebMangaData {
    #[serde(rename = "topicInfo")]
    pub topic_info: WebMangaDetails,
    #[serde(rename = "comicList", default)]
    pub comic_list: Vec<WebMangaChapter>,
}

#[derive(Deserialize)]
pub(crate) struct WebMangaDetails {
    pub title: String,
    pub vertical_image_url: String,
    pub user: WebAuthor,
    pub description: String,
    pub update_status: String,
}

#[derive(Deserialize)]
pub(crate) struct WebAuthor {
    pub nickname: String,
}

#[derive(Deserialize)]
pub(crate) struct WebMangaChapter {
    pub id: i64,
    pub title: String,
    pub created_at: i64,
}

#[derive(Deserialize)]
pub(crate) struct WebChapterPayload {
    #[serde(default)]
    pub data: Vec<WebChapterData>,
}

#[derive(Deserialize)]
pub(crate) struct WebChapterData {
    pub res: WebChapterResponse,
}

#[derive(Deserialize)]
pub(crate) struct WebChapterResponse {
    pub data: WebChapterResponseData,
}

#[derive(Deserialize)]
pub(crate) struct WebChapterResponseData {
    pub comic_info: WebChapter,
}

#[derive(Deserialize)]
pub(crate) struct WebChapter {
    #[serde(default)]
    pub comic_images: Vec<WebPage>,
}

#[derive(Deserialize)]
pub(crate) struct WebPage {
    pub url: String,
    #[serde(default)]
    pub url1280: Option<String>,
}

impl WebPage {
    pub(crate) fn image_url(&self) -> String {
        self.url1280.clone().unwrap_or_else(|| self.url.clone())
    }
}
