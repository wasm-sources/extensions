use serde::Deserialize;

#[derive(Deserialize)]
pub struct WebSearchPayload {
    #[serde(default)]
    pub data: Vec<WebSearchData>,
}

#[derive(Deserialize)]
pub struct WebSearchData {
    #[serde(rename = "dataList", default)]
    pub data_list: Vec<WebManga>,
}

#[derive(Deserialize)]
pub struct WebManga {
    pub id: i64,
    pub title: String,
    pub vertical_image_url: String,
}

#[derive(Deserialize)]
pub struct ApiSearchResponse {
    pub data: Option<ApiSearchData>,
}

#[derive(Deserialize)]
pub struct ApiSearchData {
    pub hit: Option<Vec<ApiManga>>,
    #[serde(default = "default_since")]
    pub since: i64,
}

fn default_since() -> i64 {
    -1
}

#[derive(Deserialize)]
pub struct ApiManga {
    pub id: i64,
    pub title: String,
    pub vertical_image_url: String,
}

#[derive(Deserialize)]
pub struct WebMangaPayload {
    #[serde(default)]
    pub data: Vec<WebMangaData>,
}

#[derive(Deserialize)]
pub struct WebMangaData {
    #[serde(rename = "topicInfo")]
    pub topic_info: WebMangaDetails,
    #[serde(rename = "comicList", default)]
    pub comic_list: Vec<WebMangaChapter>,
}

#[derive(Deserialize)]
pub struct WebMangaDetails {
    pub title: String,
    pub vertical_image_url: String,
    pub user: WebAuthor,
    pub description: String,
    pub update_status: String,
}

#[derive(Deserialize)]
pub struct WebAuthor {
    pub nickname: String,
}

#[derive(Deserialize)]
pub struct WebMangaChapter {
    pub id: i64,
    pub title: String,
    pub created_at: i64,
}

#[derive(Deserialize)]
pub struct WebChapterPayload {
    #[serde(default)]
    pub data: Vec<WebChapterData>,
}

#[derive(Deserialize)]
pub struct WebChapterData {
    pub res: WebChapterResponse,
}

#[derive(Deserialize)]
pub struct WebChapterResponse {
    pub data: WebChapterResponseData,
}

#[derive(Deserialize)]
pub struct WebChapterResponseData {
    pub comic_info: WebChapter,
}

#[derive(Deserialize)]
pub struct WebChapter {
    #[serde(default)]
    pub comic_images: Vec<WebPage>,
}

#[derive(Deserialize)]
pub struct WebPage {
    pub url: String,
    #[serde(default)]
    pub url1280: Option<String>,
}

impl WebPage {
    pub fn image_url(&self) -> String {
        self.url1280.clone().unwrap_or_else(|| self.url.clone())
    }
}
