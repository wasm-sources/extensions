use serde::Deserialize;

const CDN_URL: &str = "https://tomilolib.s3.regru.cloud";

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct TitlesData {
    #[serde(default)]
    pub titles: Vec<TitleData>,
    #[serde(default)]
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct Pagination {
    #[serde(default = "one")]
    pub page: i32,
    #[serde(default = "one")]
    pub pages: i32,
}

impl Default for Pagination {
    fn default() -> Self {
        Self {
            page: one(),
            pages: one(),
        }
    }
}

const fn one() -> i32 {
    1
}

#[derive(Deserialize)]
pub(crate) struct TitleData {
    #[serde(default, rename = "_id")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default, rename = "altNames")]
    pub alt_names: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default, rename = "coverImage")]
    pub cover_image: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default, rename = "isAdult")]
    pub is_adult: bool,
}

impl TitleData {
    pub(crate) fn thumbnail(&self) -> String {
        resolve_image_url(self.cover_image.as_deref())
    }

    pub(crate) fn description(&self) -> String {
        let mut out = String::new();
        let description = self.description.trim();
        if !description.is_empty() {
            out.push_str(description);
        }
        let others: Vec<&str> = self
            .alt_names
            .iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .collect();
        if !others.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("Альтернативные названия: ");
            out.push_str(&others.join(" / "));
        }
        out
    }
}

#[derive(Deserialize)]
pub(crate) struct ChaptersData {
    #[serde(default)]
    pub chapters: Vec<ChapterData>,
    #[serde(default)]
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    #[serde(default, rename = "_id")]
    pub id: String,
    #[serde(default, rename = "chapterNumber")]
    pub chapter_number: f64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "releaseDate")]
    pub release_date: Option<String>,
    #[serde(default, rename = "isPublished")]
    pub is_published: bool,
    #[serde(default, rename = "isPaid")]
    pub is_paid: bool,
    #[serde(default, rename = "unlockPrice")]
    pub unlock_price: i64,
    #[serde(default, rename = "freeAt")]
    pub free_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetail {
    #[serde(default)]
    pub pages: Vec<String>,
    #[serde(default, rename = "isPaid")]
    pub is_paid: bool,
}

pub(crate) fn resolve_image_url(path: Option<&str>) -> String {
    let Some(path) = path.filter(|value| !value.trim().is_empty()) else {
        return String::new();
    };
    let url = if path.starts_with("http") {
        path.to_owned()
    } else if path.starts_with('/') {
        format!("{CDN_URL}{path}")
    } else {
        format!("{CDN_URL}/{path}")
    };
    let uploads = format!("{CDN_URL}/uploads");
    if url.starts_with(&uploads) {
        url.replace(&uploads, CDN_URL)
    } else {
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdn_paths_are_resolved_and_uploads_stripped() {
        assert_eq!(
            resolve_image_url(Some("/uploads/titles/a/cover.jpg")),
            "https://tomilolib.s3.regru.cloud/titles/a/cover.jpg"
        );
        assert_eq!(
            resolve_image_url(Some("titles/a/cover.jpg")),
            "https://tomilolib.s3.regru.cloud/titles/a/cover.jpg"
        );
        assert_eq!(
            resolve_image_url(Some("https://tomilo-lib.ru/uploads/x.jpg")),
            "https://tomilo-lib.ru/uploads/x.jpg"
        );
        assert_eq!(resolve_image_url(None), "");
        assert_eq!(resolve_image_url(Some("   ")), "");
    }

    #[test]
    fn descriptions_join_the_summary_and_alt_names() {
        let title: TitleData = serde_json::from_str(
            r#"{"_id":"1","name":"A","description":" Текст ","altNames":["Один"," ","Два"]}"#,
        )
        .unwrap();
        assert_eq!(
            title.description(),
            "Текст\n\nАльтернативные названия: Один / Два"
        );
    }

    #[test]
    fn pagination_defaults_to_a_single_page() {
        let data: TitlesData = serde_json::from_str(r#"{"titles":[]}"#).unwrap();
        assert_eq!(data.pagination.page, 1);
        assert_eq!(data.pagination.pages, 1);
    }
}
