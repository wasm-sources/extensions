use serde::Deserialize;

#[derive(Deserialize)]
pub struct ApiResponse<T> {
    pub data: Option<T>,
}

#[derive(Deserialize)]
pub struct ListApiResponse<T> {
    pub data: Vec<T>,
    pub meta: Option<Meta>,
}

#[derive(Deserialize)]
pub struct Meta {
    #[serde(default)]
    pub pagination: Option<Pagination>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pagination {
    pub total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MangaItem {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<Genre>>,
}

#[derive(Deserialize)]
pub struct Genre {
    pub name: String,
}

#[derive(Deserialize)]
pub struct ChapterListData {
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub number: Option<f64>,
    #[serde(default)]
    pub number_text: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub access: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterReaderData {
    #[serde(default)]
    pub page_urls: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_page_count_from_the_metadata() {
        let parsed: ListApiResponse<MangaItem> = serde_json::from_value(json!({
            "data": [],
            "meta": {"pagination": {"totalPages": 7}},
        }))
        .expect("response");
        assert_eq!(
            parsed
                .meta
                .and_then(|meta| meta.pagination)
                .map(|p| p.total_pages),
            Some(7)
        );
    }

    #[test]
    fn keeps_the_optional_cover_and_genres() {
        let parsed: MangaItem = serde_json::from_value(json!({
            "id": 219,
            "title": "T",
            "cover": "/c.webp",
        }))
        .expect("item");
        assert_eq!(parsed.cover.as_deref(), Some("/c.webp"));
        assert!(parsed.cover_url.is_none());
        assert!(parsed.genres.is_none());
    }
}
