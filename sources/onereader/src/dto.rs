use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Catalog {
    pub works: Vec<Work>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct Updates {
    pub items: Vec<Work>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pagination {
    page: i32,
    #[serde(default)]
    pages: Option<i32>,
    #[serde(default)]
    total_pages: Option<i32>,
}

impl Pagination {
    pub(crate) fn has_next_page(&self) -> bool {
        self.page < self.pages.or(self.total_pages).unwrap_or(self.page)
    }
}

#[derive(Deserialize)]
pub(crate) struct WorkDetails {
    pub work: Work,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Work {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub original_name: Option<String>,
    #[serde(default)]
    pub english_title: Option<String>,
    #[serde(default)]
    pub native_title: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub synopsis: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub origin_country: Option<String>,
    #[serde(default)]
    pub release_year: Option<i32>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub publisher: Option<Publisher>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Publisher {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub work_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    pub number: f64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub posted_at: Option<String>,
    pub access_locked: bool,
}

#[derive(Deserialize)]
pub(crate) struct Manifest {
    pub chapter: ManifestChapter,
}

#[derive(Deserialize)]
pub(crate) struct ManifestChapter {
    #[serde(default)]
    pub pages: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_page_window() {
        let derived: Pagination =
            serde_json::from_value(json!({"page": 1, "totalPages": 3})).expect("pagination");
        assert!(derived.has_next_page());
        let explicit: Pagination =
            serde_json::from_value(json!({"page": 3, "pages": 3})).expect("pagination");
        assert!(!explicit.has_next_page());
        let missing: Pagination = serde_json::from_value(json!({"page": 2})).expect("pagination");
        assert!(!missing.has_next_page());
    }
}
