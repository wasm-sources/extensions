use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    #[serde(default)]
    pub success: bool,
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct AdvancedSearchResponse {
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub posts: Vec<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct QuerySearchResponse {
    pub posts: Vec<QueryPost>,
}

#[derive(Deserialize)]
pub(crate) struct QueryPost {
    pub title: String,
    pub thumb: String,
    pub link: String,
}

#[derive(Deserialize)]
pub(crate) struct SchemaGraph {
    #[serde(rename = "@graph")]
    pub graph: Vec<GraphItem>,
}

#[derive(Deserialize)]
pub(crate) struct GraphItem {
    #[serde(rename = "datePublished", default)]
    pub date_published: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct SearchRequest {
    pub query: String,
    pub filters: Vec<FilterValue>,
    #[serde(rename = "specialFilters")]
    pub special_filters: Vec<SpecialFilter>,
    pub sorting: String,
}

#[derive(Serialize)]
pub(crate) struct FilterValue {
    pub name: String,
    #[serde(rename = "filterValues")]
    pub filter_values: Vec<String>,
    pub operator: String,
}

#[derive(Serialize)]
#[serde(tag = "name")]
pub(crate) enum SpecialFilter {
    #[serde(rename = "yearFilter")]
    Year {
        #[serde(rename = "yearOperator")]
        year_operator: String,
        #[serde(rename = "yearValue")]
        year_value: String,
    },
    #[serde(rename = "pagesFilter")]
    Pages { values: PagesValues },
    #[serde(rename = "checkboxFilter")]
    Checkbox { values: CheckboxValues },
}

#[derive(Serialize)]
pub(crate) struct PagesValues {
    pub min: i32,
    pub max: i32,
}

#[derive(Serialize)]
pub(crate) struct CheckboxValues {
    pub purpose: String,
    pub checked: bool,
}
