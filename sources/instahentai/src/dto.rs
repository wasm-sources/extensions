#[derive(serde::Deserialize)]
pub(crate) struct SchemaGraphDto {
    #[serde(rename = "@graph")]
    pub graph: Vec<SchemaNodeDto>,
}

#[derive(serde::Deserialize)]
pub(crate) struct SchemaNodeDto {
    #[serde(rename = "@type")]
    pub node_type: String,
    #[serde(rename = "dateModified")]
    pub date_modified: Option<String>,
}
