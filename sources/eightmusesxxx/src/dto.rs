use crate::markdown::MarkdownDescription;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::Map;

#[derive(Deserialize)]
pub(crate) struct ComicListDto {
    pub items: Vec<ComicDto>,
}

#[derive(Deserialize)]
pub(crate) struct ComicPageDto {
    pub comic: ComicDto,
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    slug: String,
    name: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(rename = "page_count")]
    page_count: Option<i64>,
    #[serde(default)]
    pub pages: Vec<PageDto>,
    description: Option<String>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub label: String,
    #[serde(rename = "image_url")]
    pub image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    slug: String,
    name: String,
}

impl ComicDto {
    pub(crate) fn to_manga(&self) -> SManga {
        let mut description = MarkdownDescription::default();
        description.description_text(self.description.as_deref());
        description.field(
            "Pages",
            self.page_count.map(|count| count.to_string()).as_deref(),
        );
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .pages
                .iter()
                .find(|page| page.label == "cover")
                .map(|page| page.image_url.clone()),
            genre: if self.categories.is_empty() {
                None
            } else {
                Some(self.categories.join(", "))
            },
            description: description.build(),
            extra_info: self
                .page_count
                .map(|count| ext_common::api::ExtraInfo {
                    label: "Pages".to_owned(),
                    value: count.to_string(),
                })
                .into_iter()
                .collect(),
            ..SManga::default()
        }
    }

    pub(crate) fn to_chapters(&self) -> Vec<SChapter> {
        self.chapters
            .iter()
            .rev()
            .map(|chapter| SChapter {
                url: format!("{}/{}", self.slug, chapter.slug),
                name: chapter.name.clone(),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
            .collect()
    }
}
