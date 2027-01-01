use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BuildId {
    pub build_id: String,
}

#[derive(Deserialize)]
pub(crate) struct NextData<T> {
    #[serde(rename = "pageProps")]
    pub page_props: T,
}

#[derive(Deserialize)]
pub(crate) struct Browse {
    pub series: Vec<Series>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Latest {
    pub all_series: Vec<Series>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesPage {
    pub series: Series,
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPage {
    pub chapter: ChapterImages,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Series {
    pub title: String,
    pub alt_titles: Option<Vec<String>>,
    pub description: Option<String>,
    pub cover: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub tags: Option<Vec<String>>,
    pub author: Option<Vec<String>>,
    pub artist: Option<Vec<String>>,
    pub status: String,
    #[serde(rename = "series_id")]
    pub id: Option<i32>,
    #[serde(rename = "last_edit")]
    pub last_edit: i64,
    pub popularity_rank: Option<i32>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Number {
    Float(f64),
    Text(String),
}

impl Number {
    #[must_use]
    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(value) => Some(*value),
            Self::Text(text) => text.trim().parse().ok(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    #[serde(rename = "chapter")]
    pub number: Number,
    pub title: Option<String>,
    #[serde(rename = "release_date")]
    pub release_date: i64,
    #[serde(rename = "series_id")]
    pub series_id: i32,
    pub token: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterImages {
    #[serde(rename = "release_date")]
    pub release_date: i64,
    #[serde(rename = "series_id")]
    pub series_id: i32,
    pub token: String,
    pub images: serde_json::Map<String, serde_json::Value>,
}
