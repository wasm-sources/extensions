use std::sync::LazyLock;

use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::date::parse_wp_date;
use crate::html::unescape;

pub(crate) const AUTHOR: &str = "Reinbach";
pub(crate) const TRW_SLUG: &str = "this-romantic-world";
pub(crate) const GENRES: &[&str] = &["Adult", "Comedy", "Romance", "School Life", "Slice of Life"];

static CHAPTER_TITLE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*chapter\b").ok());
static CHAPTER_CATEGORY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\bchapter\b").ok());
static IMG_TAG: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)<img[^>]*>").ok());
static DATA_SRC: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)data-src="([^"]+)""#).ok());
static SRC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"(?i)\ssrc="([^"]+)""#).ok());

#[derive(Deserialize)]
pub(crate) struct Rendered {
    pub rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct WpCategory {
    pub id: i32,
    pub name: String,
    pub slug: String,
    pub count: i32,
    pub parent: i32,
    pub link: String,
}

#[derive(Deserialize)]
pub(crate) struct WpPostMarker {
    pub id: i32,
    pub date: String,
    pub title: Rendered,
    pub link: String,
}

#[derive(Deserialize)]
pub(crate) struct WpPostPage {
    #[serde(rename = "id")]
    pub _id: i32,
    pub title: Rendered,
    pub content: Rendered,
}

#[derive(Deserialize)]
pub(crate) struct WpContent {
    pub content: Rendered,
}

pub(crate) fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))
}

#[must_use]
pub(crate) fn is_story(category: &WpCategory) -> bool {
    category.parent == 0
        && category.count > 1
        && !category.link.trim().is_empty()
        && !category.name.to_lowercase().contains("uncategor")
        && !CHAPTER_CATEGORY
            .as_ref()
            .is_some_and(|re| re.is_match(&category.name))
}

#[must_use]
pub(crate) fn is_chapter_title(title: &str) -> bool {
    CHAPTER_TITLE.as_ref().is_some_and(|re| re.is_match(title))
}

#[must_use]
pub(crate) fn to_smanga(category: &WpCategory, cover: Option<String>) -> SManga {
    let mut memo = Map::new();
    memo.insert("slug".to_owned(), Value::from(category.slug.clone()));
    SManga {
        url: category.id.to_string(),
        title: Some(unescape(&category.name)),
        artist: None,
        author: None,
        description: None,
        genres: GENRES.iter().map(|v| (*v).to_owned()).collect(),
        status: 0,
        thumbnail_url: cover,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo,
        ..Default::default()
    }
}

#[must_use]
pub(crate) fn image_url(html: &str) -> Option<String> {
    let tag = IMG_TAG.as_ref()?.find(html)?.as_str();
    let raw = DATA_SRC
        .as_ref()
        .and_then(|re| re.captures(tag))
        .or_else(|| SRC.as_ref().and_then(|re| re.captures(tag)))?
        .get(1)?
        .as_str()
        .to_owned();
    let cleaned = raw.replace("&amp;", "&").replace("&#038;", "&");
    cleaned.starts_with("http").then_some(cleaned)
}

pub(crate) fn chapters(markers: Vec<WpPostMarker>, category_id: i32) -> Vec<SChapter> {
    let mut filtered: Vec<WpPostMarker> = markers
        .into_iter()
        .filter(|marker| is_chapter_title(&unescape(&marker.title.rendered)))
        .collect();
    filtered.sort_by_key(|marker| parse_wp_date(&marker.date));
    let mut chapters: Vec<SChapter> = filtered
        .iter()
        .enumerate()
        .map(|(index, marker)| {
            let mut memo = Map::new();
            memo.insert("path".to_owned(), Value::from(path_of(&marker.link)));
            memo.insert("category".to_owned(), Value::from(category_id));
            SChapter {
                url: marker.id.to_string(),
                name: unescape(&marker.title.rendered),
                number: Some((index + 1).to_string()),
                chapter_number: chapter_number(index),
                scanlator: None,
                date_upload: parse_wp_date(&marker.date),
                memo,
                ..Default::default()
            }
        })
        .collect();
    chapters.reverse();
    chapters
}

fn chapter_number(index: usize) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "the original stores the 1-based chapter index as a float"
    )]
    let number = (index + 1) as f32;
    number
}

fn path_of(link: &str) -> String {
    url::Url::parse(link).map_or_else(|_| link.to_owned(), |url| url.path().to_owned())
}

#[must_use]
pub(crate) fn to_pages(urls: &[String]) -> Vec<Page> {
    urls.iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url.clone()),
            music_key: None,
        })
        .collect()
}

pub(crate) fn scraped_description(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let selector = scraper::Selector::parse("p").ok()?;
    let paragraphs: Vec<String> = doc
        .select(&selector)
        .map(|paragraph| crate::html::jsoup_text(paragraph))
        .filter(|text| !text.is_empty())
        .take_while(|text| !text.to_lowercase().starts_with("let"))
        .collect();
    (!paragraphs.is_empty()).then(|| paragraphs.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn category(name: &str, parent: i32, count: i32) -> WpCategory {
        WpCategory {
            id: 4,
            name: name.to_owned(),
            slug: "slug".to_owned(),
            count,
            parent,
            link: "https://reinbachart.com/category/slug/".to_owned(),
        }
    }

    #[test]
    fn only_top_level_story_categories_are_stories() {
        assert!(is_story(&category("This Romantic World", 0, 489)));
        assert!(!is_story(&category("TRW Chapter 11", 0, 66)));
        assert!(!is_story(&category("Uncategorized", 0, 5)));
        assert!(!is_story(&category("This Romantic World", 3, 489)));
        assert!(!is_story(&category("This Romantic World", 0, 1)));
    }

    #[test]
    fn matches_chapter_markers() {
        assert!(is_chapter_title("  Chapter One – Welcome"));
        assert!(!is_chapter_title("TRW Page 419"));
    }

    #[test]
    fn picks_the_image_url_from_rendered_html() {
        let html = r#"<figure><img src="https://x.test/a.jpg" alt="a"></figure>"#;
        assert_eq!(image_url(html).as_deref(), Some("https://x.test/a.jpg"));
        assert_eq!(
            image_url("<img data-src=\"https://x.test/b.jpg\" src=\"https://x.test/c.jpg\">")
                .as_deref(),
            Some("https://x.test/b.jpg")
        );
        assert_eq!(
            image_url("<img src=\"https://x.test/a.jpg?w=1&amp;h=2\">").as_deref(),
            Some("https://x.test/a.jpg?w=1&h=2")
        );
        assert!(image_url("<figure>plain</figure>").is_none());
        assert!(image_url("<img src=\"relative.jpg\">").is_none());
    }

    #[test]
    fn takes_paragraphs_until_the_cast_list() {
        let html = "<p>First.</p><p>Second.</p><p>Let's meet the cast!</p><p>After.</p>";
        assert_eq!(
            scraped_description(html).as_deref(),
            Some("First.\n\nSecond.")
        );
        assert!(scraped_description("<p>Let's meet the cast!</p>").is_none());
    }
}
