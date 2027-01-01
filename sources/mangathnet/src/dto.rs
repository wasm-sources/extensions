use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryEntry {
    slug: String,
    pub content_type: String,
    pub title: String,
    search_text: String,
    cover_url: Option<String>,
    status: String,
    pub tags: Vec<String>,
    pub total_views: i64,
    pub bookmark_count: i64,
    rating_average: Option<f64>,
    rating_count: i32,
    updated_at: String,
    latest_published_at: Option<String>,
}

impl LibraryEntry {
    pub(crate) fn updated(&self) -> &str {
        self.latest_published_at
            .as_deref()
            .unwrap_or(&self.updated_at)
    }

    pub(crate) fn rating(&self) -> f64 {
        if self.rating_count > 0 {
            self.rating_average.unwrap_or(0.0)
        } else {
            -1.0
        }
    }

    pub(crate) fn matches(&self, search_text: &str, status: Option<&str>, tags: &[String]) -> bool {
        self.search_text.contains(search_text)
            && status.is_none_or(|status| self.status == status)
            && tags
                .iter()
                .all(|tag| self.tags.iter().any(|own| own.to_lowercase() == *tag))
    }

    pub(crate) fn path(&self) -> String {
        format!("/{}/{}", self.content_type, self.slug)
    }

    pub(crate) fn cover_path(&self) -> Option<&str> {
        self.cover_url
            .as_deref()
            .map(|url| url.strip_prefix("/api/assets").unwrap_or(url))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Series {
    pub chapters: Vec<Chapter>,
    synopsis: Option<String>,
    pub tags: Vec<String>,
    translator: Option<String>,
    #[serde(default)]
    pub coin_prices: HashMap<String, Value>,
}

impl Series {
    pub(crate) fn synopsis(&self) -> Option<&str> {
        self.synopsis.as_deref()
    }

    pub(crate) fn translator(&self) -> Option<&str> {
        self.translator.as_deref()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    pub id: String,
    #[serde(rename = "chapterNumber")]
    number: f64,
    title: Option<String>,
    published_at: Option<String>,
}

impl Chapter {
    pub(crate) fn number(&self) -> f64 {
        self.number
    }

    pub(crate) fn label(&self) -> String {
        match self.title.as_deref().filter(|title| !title.is_empty()) {
            Some(title) => title.to_owned(),
            None => format!("Chapter {}", self.number),
        }
    }

    pub(crate) fn published_at(&self) -> Option<&str> {
        self.published_at.as_deref()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    pages: Vec<PageDto>,
}

impl ChapterData {
    pub(crate) fn image_urls(&self) -> Vec<String> {
        self.pages
            .iter()
            .filter_map(|page| {
                page.translated_image_url
                    .clone()
                    .or_else(|| page.image_url.clone())
            })
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageDto {
    image_url: Option<String>,
    translated_image_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct JsonLd {
    #[serde(rename = "@graph")]
    graph: Vec<JsonLdSeries>,
}

impl JsonLd {
    pub(crate) fn series(&self) -> Option<&JsonLdSeries> {
        self.graph.iter().find(|entry| entry.kind == "ComicSeries")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JsonLdSeries {
    #[serde(rename = "@type")]
    kind: String,
    pub name: Option<String>,
    #[serde(default)]
    pub alternate_name: Vec<String>,
    pub author: Option<JsonLdPerson>,
    pub image: Option<String>,
    pub creative_work_status: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct JsonLdPerson {
    pub name: String,
}
