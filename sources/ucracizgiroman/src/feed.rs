use std::sync::LazyLock;

use ext_common::api::{SManga, SourceError};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde::Deserialize;
use url::Url;

use crate::{BASE_URL, invalid_url, missing_element};

const PAGE_SIZE: usize = 24;
const QUERY_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'*')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_');
static IMAGE_SIZE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[sw][0-9]+[^/]*$").ok());

pub(crate) fn feed_url(page: i32, query: &str, order: &str) -> String {
    let text = format!("DURUM {}", query.trim());
    let start = page.wrapping_sub(1).wrapping_mul(24).wrapping_add(1);
    let maximum = PAGE_SIZE + 1;
    format!(
        "{BASE_URL}/feeds/posts/summary?alt=json&q={}&orderby={order}&start-index={start}&max-results={maximum}",
        encode_query(text.trim())
    )
}

pub(crate) fn encode_query(text: &str) -> String {
    utf8_percent_encode(text, QUERY_COMPONENT).to_string()
}

pub(crate) fn cover_url(url: &str) -> String {
    if let Some((path, file)) = url.rsplit_once('/')
        && !file.is_empty()
        && let Some((prefix, size)) = path.rsplit_once('/')
        && IMAGE_SIZE
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(size))
    {
        return format!("{prefix}/s0/{file}");
    }
    url.to_owned()
}

#[derive(Deserialize)]
pub(crate) struct FeedResponse {
    feed: Feed,
}

impl FeedResponse {
    pub(crate) fn into_page(self) -> Result<ext_common::api::MangasPage, SourceError> {
        let has_next_page = self.feed.entry.len() > PAGE_SIZE;
        let mangas = self
            .feed
            .entry
            .into_iter()
            .take(PAGE_SIZE)
            .map(Post::into_manga)
            .collect::<Result<_, _>>()?;
        Ok(ext_common::api::MangasPage {
            mangas,
            has_next_page,
        })
    }
}

#[derive(Deserialize)]
struct Feed {
    #[serde(default)]
    entry: Vec<Post>,
}

#[derive(Deserialize)]
struct Post {
    title: Text,
    link: Vec<Link>,
    #[serde(rename = "media$thumbnail")]
    thumbnail: Option<Thumbnail>,
}

impl Post {
    fn into_manga(self) -> Result<SManga, SourceError> {
        let href = self.link.into_iter().find(|link| link.rel == "alternate")
            .ok_or_else(|| SourceError::Other("java.util.NoSuchElementException: Collection contains no element matching the predicate.".to_owned()))?.href;
        let url = Url::parse(&href).map_err(invalid_url)?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(missing_element());
        }
        Ok(SManga {
            url: url.path().to_owned(),
            title: Some(self.title.text.trim().to_owned()),
            thumbnail_url: self.thumbnail.map(|thumbnail| cover_url(&thumbnail.url)),
            ..SManga::default()
        })
    }
}

#[derive(Deserialize)]
struct Text {
    #[serde(rename = "$t")]
    text: String,
}

#[derive(Deserialize)]
struct Link {
    rel: String,
    href: String,
}

#[derive(Deserialize)]
struct Thumbnail {
    url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blogger_feed_uses_one_based_offsets_and_percent_encoded_spaces() {
        assert_eq!(
            feed_url(3, "  çizgi + roman  ", "published"),
            format!(
                "{BASE_URL}/feeds/posts/summary?alt=json&q=DURUM%20%C3%A7izgi%20%2B%20roman&orderby=published&start-index=49&max-results=25"
            ),
        );
    }

    #[test]
    fn cover_size_changes_only_the_segment_before_the_filename() {
        assert_eq!(
            cover_url("https://images.example/s90/w72-h72-c/cover.jpg"),
            "https://images.example/s90/s0/cover.jpg"
        );
        assert_eq!(
            cover_url("https://images.example/s90/w72/"),
            "https://images.example/s90/w72/"
        );
    }
}
