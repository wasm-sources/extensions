use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiResponseDto<T> {
    pub data: T,
    #[serde(default)]
    pub meta: Option<PaginationMetaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PaginationMetaDto {
    #[serde(default = "one")]
    pub page: i32,
    #[serde(default = "twenty")]
    pub per_page: i32,
    #[serde(default)]
    pub total: i32,
}

fn one() -> i32 {
    1
}

fn twenty() -> i32 {
    20
}

impl PaginationMetaDto {
    pub(crate) fn has_next_page(&self) -> bool {
        self.page * self.per_page < self.total
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchMediaDto {
    pub id: String,
    #[serde(default)]
    pub titles: Vec<String>,
    #[serde(default)]
    pub main_title: Option<MainTitleDto>,
    #[serde(default)]
    pub cover_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MainTitleDto {
    pub title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MediaDetailsDto {
    pub id: String,
    #[serde(default)]
    pub synopsis: Option<std::collections::HashMap<String, Option<String>>>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub tags: Vec<MediaTagDto>,
    #[serde(default)]
    pub titles: Vec<MediaTitleDto>,
    #[serde(default)]
    pub covers: Vec<MediaCoverDto>,
    #[serde(default)]
    pub staffs: Vec<MediaStaffDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MediaTagDto {
    pub key: String,
    #[serde(default)]
    pub is_spoiler: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MediaTitleDto {
    pub title: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub is_main_title: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MediaCoverDto {
    pub url: String,
    #[serde(default)]
    pub is_main_cover: bool,
}

#[derive(Deserialize)]
pub(crate) struct MediaStaffDto {
    pub name: String,
    #[serde(default)]
    pub role: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub number: f64,
    #[serde(default)]
    pub volume: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub is_external: bool,
    #[serde(default)]
    pub groups: Vec<ScanGroupDto>,
    #[serde(default)]
    pub uploader: Option<UploaderDto>,
}

fn default_language() -> String {
    "pt_br".to_owned()
}

#[derive(Deserialize)]
pub(crate) struct ScanGroupDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UploaderDto {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub display_username: Option<String>,
}

impl UploaderDto {
    pub(crate) fn best_name(&self) -> Option<String> {
        non_blank(self.display_username.as_deref()).or_else(|| {
            self.username
                .as_deref()
                .map(|name| name.strip_prefix('.').unwrap_or(name))
                .and_then(|name| {
                    if name.trim().is_empty() {
                        None
                    } else {
                        Some(name.to_owned())
                    }
                })
        })
    }
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatestChapterDto {
    pub media_id: String,
    pub media_title: String,
    #[serde(default)]
    pub media_cover_url: Option<String>,
    #[serde(default = "default_language")]
    pub language: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailsDto {
    #[serde(default)]
    pub pages: Vec<ChapterPageDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    pub url: String,
}
