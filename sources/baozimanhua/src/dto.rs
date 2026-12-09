use serde::Deserialize;

#[derive(Deserialize)]
pub struct FilterGroup {
    pub param: String,
    pub options: Vec<FilterOption>,
}

#[derive(Deserialize)]
pub struct FilterOption {
    pub name: String,
    pub value: String,
}
