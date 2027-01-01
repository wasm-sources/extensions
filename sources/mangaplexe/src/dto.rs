use std::sync::LazyLock;

use regex::Regex;
use scraper::Html;
use serde::Deserialize;

use ext_common::api::{SManga, SourceError, UpdateStrategy};

use crate::markdown::MarkdownDescription;

static SHORTCODE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\[\w+[^\]]*]").ok());

#[derive(Deserialize)]
pub(crate) struct Category {
    pub id: i64,
    count: i64,
    description: String,
    #[serde(rename = "_embedded")]
    embedded: Embedded,
}

#[derive(Deserialize)]
struct Embedded {
    up: Vec<Parent>,
}

#[derive(Deserialize)]
struct Parent {
    name: String,
}

impl Category {
    pub(crate) fn to_smanga(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let parent = self.embedded.up.first().ok_or_else(empty_list)?;
        let genre = parent.name.trim_end_matches(" Hentai").to_owned();
        let fragment = Html::parse_fragment(&strip_shortcodes(&self.description));
        let mut description = MarkdownDescription::default();
        description.field("Images", Some(&self.count.to_string()));
        description.description_html(fragment.root_element(), None);
        Ok(SManga {
            url: manga.url.clone(),
            title: manga.title.clone(),
            artist: None,
            author: None,
            extra_info: vec![ext_common::api::ExtraInfo {
                label: "Images".into(),
                value: self.count.to_string(),
            }],
            description: description.build(),
            genre: Some(genre),
            status: 2,
            thumbnail_url: manga.thumbnail_url.clone(),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
    }
}

pub(crate) fn empty_list() -> SourceError {
    SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
}

fn strip_shortcodes(description: &str) -> String {
    SHORTCODE.as_ref().map_or_else(
        || description.to_owned(),
        |regex| regex.replace_all(description, "").into_owned(),
    )
}

#[derive(Deserialize)]
pub(crate) struct Post {
    #[serde(rename = "date_gmt")]
    pub date_gmt: String,
    #[serde(rename = "featured_media")]
    pub featured_media: i64,
}

#[derive(Deserialize)]
pub(crate) struct Media {
    #[serde(rename = "source_url")]
    pub source_url: String,
}
