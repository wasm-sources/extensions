#[derive(serde::Deserialize)]
pub struct SchemaGraphDto {
    #[serde(rename = "@graph")]
    pub graph: Vec<SchemaNodeDto>,
}

#[derive(serde::Deserialize)]
pub struct SchemaNodeDto {
    #[serde(rename = "@type")]
    pub node_type: String,
    #[serde(rename = "dateModified")]
    pub date_modified: Option<String>,
}
