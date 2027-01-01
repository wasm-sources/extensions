use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ProjectList {
    #[serde(default)]
    pub data: Vec<Project>,
    #[serde(default, rename = "next_page_url")]
    pub next_page_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Project {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub cover: Option<String>,
    pub category: String,
    pub lang: String,
    #[serde(default, rename = "updated_at")]
    pub updated_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ProjectResponse {
    pub project: ProjectDetails,
}

#[derive(Deserialize)]
pub(crate) struct ProjectDetails {
    pub id: i64,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub cover: Option<String>,
    pub category: String,
    pub lang: String,
    #[serde(default, rename = "author_name")]
    pub author_name: Option<String>,
    #[serde(default)]
    pub author: Option<User>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub rating: Option<f32>,
    #[serde(default, rename = "reviews_count")]
    pub reviews_count: Option<i32>,
    #[serde(rename = "chapter_mode")]
    pub chapter_mode: bool,
    #[serde(default, rename = "created_at")]
    pub created_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct User {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    #[serde(default)]
    pub data: Vec<Chapter>,
    pub total: i32,
    #[serde(rename = "per_page")]
    pub per_page: i32,
}

impl ChapterList {
    pub(crate) fn last_page(&self) -> i32 {
        (self.total + self.per_page - 1) / self.per_page
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub id: i64,
    pub number: f32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub coins: i32,
    #[serde(default, rename = "published_at")]
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderResponse {
    pub chapter: ReaderChapter,
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapter {
    pub project_id: i64,
}

#[derive(Deserialize)]
pub(crate) struct PageList {
    #[serde(default)]
    pub pages: Vec<PageEntry>,
}

#[derive(Deserialize)]
pub(crate) struct PageEntry {
    pub id: i64,
}
