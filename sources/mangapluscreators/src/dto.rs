use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct MpcResponse {
    pub status: String,
    pub titles: Option<Vec<MpcTitle>>,
}

#[derive(Deserialize)]
pub(crate) struct MpcTitle {
    pub title: String,
    pub thumbnail: String,
    pub author: MpcAuthor,
    #[serde(rename = "latest_episode")]
    pub latest_episode: MpcLatestEpisode,
}

#[derive(Deserialize)]
pub(crate) struct MpcAuthor {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct MpcLatestEpisode {
    #[serde(rename = "title_connect_id")]
    pub title_connect_id: String,
}

#[derive(Deserialize)]
pub(crate) struct MpcReaderDataPages {
    pub pc: Vec<MpcReaderPage>,
}

#[derive(Deserialize)]
pub(crate) struct MpcReaderPage {
    #[serde(rename = "page_no")]
    pub page_no: i32,
    #[serde(rename = "image_url")]
    pub image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct MpcReaderDataTitle {
    pub title: String,
    pub thumbnail: String,
    #[serde(rename = "contents_id")]
    pub contents_id: String,
}
