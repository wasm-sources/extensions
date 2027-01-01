use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ContentResponse {
    #[serde(rename = "TotalResults", default)]
    pub total_results: i32,
    #[serde(rename = "Contents", default)]
    pub contents: Vec<Content>,
}

#[derive(Deserialize)]
pub(crate) struct Content {
    #[serde(rename = "SeriesID")]
    pub series_id: String,
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Images")]
    pub images: Option<Images>,
    #[serde(rename = "Category")]
    pub category: String,
    #[serde(rename = "Writers")]
    pub writers: Option<Vec<Writer>>,
    #[serde(rename = "Explain")]
    pub explain: Option<String>,
    #[serde(rename = "Tags")]
    pub tags: Option<Vec<String>>,
    #[serde(rename = "Product")]
    pub product: Option<Product>,
}

#[derive(Deserialize)]
pub(crate) struct Images {
    #[serde(rename = "Series")]
    pub series: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Writer {
    pub name: String,
    #[serde(rename = "role_name")]
    pub role_name: String,
}

#[derive(Deserialize)]
pub(crate) struct Product {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "StartDate")]
    pub start_date: Option<String>,
    #[serde(rename = "EndDate")]
    pub end_date: Option<String>,
    #[serde(rename = "DownloadURL")]
    pub download_url: String,
    #[serde(rename = "SalesUnit")]
    pub sales_unit: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PublusContent {
    pub url: Option<String>,
}
