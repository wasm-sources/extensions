use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::parse::{chapter_from_dto, series_path};

#[derive(Deserialize)]
pub(crate) struct CategoryDto {
    pub id: i64,
    pub name: String,
    pub description: String,
}

#[derive(Deserialize)]
pub(crate) struct PostLinkDto {
    link: String,
}

impl PostLinkDto {
    pub(crate) fn series_url(&self) -> String {
        series_path(&self.link)
    }
}

#[derive(Deserialize)]
pub(crate) struct PostDto {
    #[serde(rename = "date_gmt")]
    date_gmt: String,
    title: RenderedDto,
    link: String,
}

impl PostDto {
    pub(crate) fn to_s_chapter(&self) -> SChapter {
        chapter_from_dto(&self.date_gmt, &self.title.rendered, &self.link)
    }
}

#[derive(Deserialize)]
pub(crate) struct RenderedDto {
    rendered: String,
}

pub(crate) fn details_from_category(manga: &SManga, category: &CategoryDto) -> SManga {
    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::from(category.id));
    SManga {
        url: manga.url.clone(),
        title: Some(category.name.clone()),
        description: (!category.description.trim().is_empty())
            .then(|| category.description.trim().to_owned()),
        thumbnail_url: manga.thumbnail_url.clone(),
        memo,
        initialized: true,
        ..manga.clone()
    }
}
