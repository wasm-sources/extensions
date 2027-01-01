use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ShinigamiBrowseDto {
    pub data: Vec<ShinigamiBrowseDataDto>,
    pub meta: MetaDto,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiBrowseDataDto {
    #[serde(rename = "cover_portrait_url")]
    portrait_url: Option<String>,
    #[serde(rename = "cover_image_url")]
    image_url: Option<String>,
    #[serde(rename = "manga_id")]
    pub manga_id: String,
    pub title: String,
}

impl ShinigamiBrowseDataDto {
    pub(crate) fn thumbnail(&self) -> Option<String> {
        non_blank(self.image_url.as_deref()).or_else(|| non_blank(self.portrait_url.as_deref()))
    }
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

#[derive(Deserialize)]
pub(crate) struct MetaDto {
    #[serde(rename = "has_next")]
    pub has_next: bool,
    #[serde(rename = "next_cursor")]
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiMangaDetailDto {
    pub data: ShinigamiMangaDetailDataDto,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiMangaDetailDataDto {
    pub title: Option<String>,
    #[serde(rename = "cover_portrait_url")]
    portrait_url: Option<String>,
    #[serde(rename = "cover_image_url")]
    image_url: Option<String>,
    #[serde(rename = "alternative_title")]
    pub alt_title: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub status: i32,
    #[serde(default)]
    pub taxonomy: std::collections::HashMap<String, Vec<TaxonomyItemDto>>,
    #[serde(rename = "weighted_score")]
    pub weighted_score: Option<f64>,
    #[serde(rename = "rating_count")]
    pub rating_count: Option<i64>,
    #[serde(rename = "bookmark_count")]
    pub bookmark_count: Option<i64>,
    #[serde(rename = "view_count")]
    pub view_count: Option<i64>,
}

impl ShinigamiMangaDetailDataDto {
    pub(crate) fn thumbnail(&self) -> Option<String> {
        non_blank(self.image_url.as_deref()).or_else(|| non_blank(self.portrait_url.as_deref()))
    }

    pub(crate) fn taxonomy_names(&self, key: &str) -> Option<String> {
        self.taxonomy.get(key).map(|items| {
            items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct TaxonomyItemDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiChapterListDto {
    #[serde(rename = "data")]
    pub chapter_list: Vec<ShinigamiChapterListDataDto>,
    pub meta: MetaDto,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiChapterListDataDto {
    #[serde(rename = "release_date", default)]
    pub date: String,
    #[serde(rename = "chapter_title", default)]
    pub title: String,
    #[serde(rename = "chapter_number")]
    pub name: f64,
    #[serde(rename = "chapter_id")]
    pub chapter_id: String,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiPageListDto {
    #[serde(rename = "data")]
    pub page_list: ShinigamiPagesDataDto,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiPagesDataDto {
    #[serde(rename = "base_url")]
    pub base_url: String,
    #[serde(rename = "chapter")]
    pub chapter_page: ShinigamiPagesData2Dto,
}

#[derive(Deserialize)]
pub(crate) struct ShinigamiPagesData2Dto {
    pub path: String,
    #[serde(rename = "data", default)]
    pub pages: Vec<String>,
}
