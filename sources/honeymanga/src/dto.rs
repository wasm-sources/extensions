use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogResponse {
    pub data: Vec<ResponseData>,
    #[serde(default)]
    pub cursor_next: Option<serde_json::Value>,
}

impl CatalogResponse {
    pub(crate) fn has_next_page(&self) -> bool {
        self.cursor_next
            .as_ref()
            .is_some_and(|cursor| cursor.as_object().is_some_and(|map| !map.is_empty()))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResponseData {
    pub id: String,
    pub poster_id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    pub adult: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompleteManga {
    #[serde(rename = "rate")]
    pub rate: Option<f64>,
    #[serde(rename = "votenums")]
    pub votenums: Option<serde_json::Value>,
    #[serde(rename = "likes")]
    pub likes: Option<String>,
    #[serde(rename = "views")]
    pub views: Option<String>,
    #[serde(rename = "bookmarked")]
    pub bookmarked: Option<String>,
    #[serde(rename = "alternativeTitle")]
    pub alternative_title: Option<String>,
    #[serde(rename = "translationStatus")]
    pub translation_status: Option<String>,
    pub id: String,
    pub poster_id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub authors: Option<Vec<String>>,
    #[serde(default)]
    pub artists: Option<Vec<String>>,
    #[serde(default)]
    pub genres_and_tags: Option<Vec<String>>,
    #[serde(default)]
    pub title_status: Option<String>,
    #[serde(default)]
    pub adult: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    #[serde(default)]
    pub data: Vec<ChapterItem>,
    #[serde(default)]
    pub total: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterItem {
    #[serde(rename = "likes")]
    pub likes: Option<i64>,
    #[serde(rename = "views")]
    pub views: Option<i64>,
    pub id: String,
    pub volume: i32,
    pub chapter_num: i32,
    #[serde(default)]
    pub sub_chapter_num: i32,
    #[serde(default)]
    pub title: String,
    pub manga_id: String,
    #[serde(default)]
    pub last_updated: Option<String>,
    pub is_monetized: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Frame {
    pub frame_index: i32,
    pub data_url: String,
}

#[derive(Serialize)]
pub(crate) struct SearchRequestBody {
    pub page: i32,
    #[serde(rename = "pageSize")]
    pub page_size: i32,
    pub sort: SearchSort,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<SearchFilter>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchSort {
    pub sort_by: String,
    pub sort_order: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchFilter {
    #[serde(rename = "filterBy")]
    pub by: String,
    #[serde(rename = "filterOperator")]
    pub operator: String,
    #[serde(rename = "filterValue")]
    pub value: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_a_next_page_only_for_a_usable_cursor() {
        let full: CatalogResponse =
            serde_json::from_value(json!({"data": [], "cursorNext": {"id": 1}})).expect("catalog");
        assert!(full.has_next_page());
        let empty: CatalogResponse =
            serde_json::from_value(json!({"data": [], "cursorNext": {}})).expect("catalog");
        assert!(!empty.has_next_page());
        let absent: CatalogResponse = serde_json::from_value(json!({"data": []})).expect("catalog");
        assert!(!absent.has_next_page());
    }

    #[test]
    fn serializes_the_request_body_compactly() {
        let body = SearchRequestBody {
            page: 1,
            page_size: 30,
            sort: SearchSort {
                sort_by: "likes".to_owned(),
                sort_order: "DESC".to_owned(),
            },
            filters: Some(vec![SearchFilter {
                by: "type".to_owned(),
                operator: "NOT_IN".to_owned(),
                value: vec!["Новела".to_owned()],
            }]),
        };
        assert_eq!(
            serde_json::to_string(&body).ok().as_deref(),
            Some(
                r#"{"page":1,"pageSize":30,"sort":{"sortBy":"likes","sortOrder":"DESC"},"filters":[{"filterBy":"type","filterOperator":"NOT_IN","filterValue":["Новела"]}]}"#
            )
        );
    }
}
