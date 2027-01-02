use std::sync::LazyLock;

use ext_common::api::{ReadingMode, SManga};
use ext_common::markdown::MarkdownDescription;
use regex::Regex;
use scraper::Html;
use serde::Deserialize;

static AUTHOR_SEPARATOR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\\,|\|").ok());

#[derive(Deserialize)]
pub(crate) struct MangaList {
    #[serde(default = "default_end")]
    pub(crate) end: i32,
    #[serde(default)]
    pub(crate) data: Vec<MangaDto>,
}

fn default_end() -> i32 {
    1
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: i32,
    name: String,
    author: String,
    state: String,
    cover: String,
    content: String,
    tags: Vec<String>,
}

impl MangaDto {
    pub(crate) fn into_smanga(self) -> SManga {
        let genres: Vec<String> = self.tags.iter().map(|tag| tag.trim().to_owned()).collect();
        let mode = reading_mode(&self.tags);
        SManga {
            url: self.id.to_string(),
            title: Some(clean_title(&unescape_entities(&self.name))),
            thumbnail_url: Some(self.cover),
            author: clean_author(&self.author),
            status: match self.state.as_str() {
                "1" => 2,
                "0" => 1,
                _ => 0,
            },
            description: clean_description(&self.content),
            genres,
            reading_mode: mode,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ImageList {
    data: ImageListData,
}

impl ImageList {
    pub(crate) fn into_urls(self) -> Vec<String> {
        self.data.pic.into_iter().map(|image| image.pic).collect()
    }
}

#[derive(Deserialize)]
struct ImageListData {
    pic: Vec<ImageItem>,
}

#[derive(Deserialize)]
struct ImageItem {
    pic: String,
}

pub(crate) fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
}

pub(crate) fn clean_title(text: &str) -> String {
    text.strip_suffix('~').unwrap_or(text).to_owned()
}

pub(crate) fn clean_author(text: &str) -> Option<String> {
    if text == "N/A" {
        return None;
    }
    if let Some(regex) = AUTHOR_SEPARATOR.as_ref() {
        Some(regex.replace_all(text, ", ").into_owned())
    } else {
        Some(text.to_owned())
    }
}

pub(crate) fn clean_description(text: &str) -> Option<String> {
    let unescaped = unescape_entities(text);
    let after = unescaped
        .split_once("的高人气漫画，漫画简介：")
        .map_or(unescaped.as_str(), |(_, rest)| rest);
    let cleaned = after.replace('\\', "");
    let mut markdown = MarkdownDescription::default();
    markdown.description_text(&cleaned);
    markdown.build()
}

pub(crate) fn reading_mode(tags: &[String]) -> Option<ReadingMode> {
    tags.iter()
        .any(|tag| tag == "长条")
        .then_some(ReadingMode::LongStrip)
}
