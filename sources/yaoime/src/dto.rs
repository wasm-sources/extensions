use std::collections::HashMap;

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterListDto {
    pub groups: Vec<ChapterGroupDto>,
    pub sources: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterGroupDto {
    pub label: String,
    pub num: Option<f32>,
    pub num_real: i32,
    pub vol: Option<f32>,
    pub created_at: i64,
    #[serde(default)]
    pub extra: bool,
    pub variants: Vec<VariantDto>,
}

impl ChapterGroupDto {
    pub fn is_numbered(&self) -> bool {
        !self.extra && self.num_real == 1 && self.num.is_some()
    }

    pub fn whole_number(&self) -> f32 {
        self.num.unwrap_or_default().floor()
    }

    pub fn number(&self) -> f32 {
        self.num.filter(|_| self.num_real == 1).unwrap_or(-1.0)
    }
}

#[derive(Deserialize)]
pub struct VariantDto {
    pub id: i64,
    pub s: i32,
    pub lang: Option<String>,
    #[serde(default)]
    pub d: i32,
}

impl VariantDto {
    pub fn language(&self) -> &str {
        self.lang.as_deref().unwrap_or("en")
    }
}

#[derive(Deserialize)]
pub struct ReaderDto {
    pub chapter: ReaderChapterDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderChapterDto {
    pub pages: Vec<ReaderPageDto>,
    pub sealed: Option<String>,
    #[serde(default)]
    pub sources: HashMap<String, String>,
}

#[derive(Deserialize)]
pub struct ReaderPageDto {
    pub hash: String,
    pub w: Option<i32>,
}

#[derive(Deserialize)]
pub struct SealedPagesDto {
    pub p: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesLdDto {
    #[serde(rename = "@type")]
    pub kind: String,
    pub url: Option<String>,
    pub name: Option<String>,
    pub image: Option<String>,
    #[serde(default)]
    pub alternate_name: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub struct FilterDataDto {
    pub genres: Vec<NamedDto>,
    pub tags: Vec<NamedDto>,
    pub types: Vec<ValueDto>,
    pub statuses: Vec<ValueDto>,
    pub content: Vec<ValueDto>,
    pub demographics: Vec<ValueDto>,
}

#[derive(Clone, Deserialize)]
pub struct NamedDto {
    pub name: String,
}

#[derive(Clone, Deserialize)]
pub struct ValueDto {
    pub value: String,
}
