#[derive(Default, serde::Deserialize)]
pub(crate) struct ComicSeriesLd {
    #[serde(rename = "@type", default)]
    pub node_type: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub genre: String,
    pub author: Option<AuthorLd>,
}

#[derive(serde::Deserialize)]
pub(crate) struct AuthorLd {
    #[serde(default)]
    pub name: String,
}

#[derive(Default, serde::Deserialize)]
pub(crate) struct SearchResultDto {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub url: String,
}
