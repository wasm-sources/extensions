use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga, SourceError};
use regex::Regex;
use serde::Deserialize;
use url::Url;

pub(crate) const SERIES_LABEL: &str = "Series";

static IMAGE_SIZE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/s\d+(-[^/]*)?/").ok());

#[derive(Deserialize)]
pub(crate) struct FeedResponse {
    pub feed: Feed,
}

#[derive(Deserialize)]
pub(crate) struct Feed {
    #[serde(rename = "openSearch$totalResults")]
    total_results: Text,
    #[serde(rename = "openSearch$startIndex")]
    start_index: Text,
    #[serde(default)]
    pub entry: Vec<Entry>,
}

impl Feed {
    pub(crate) fn next_start_index(&self) -> i64 {
        self.start_index.value.parse::<i64>().unwrap_or(0)
            + i64::try_from(self.entry.len()).unwrap_or(0)
    }

    pub(crate) fn has_next_page(&self) -> bool {
        !self.entry.is_empty()
            && self.next_start_index() <= self.total_results.value.parse::<i64>().unwrap_or(0)
    }
}

#[derive(Deserialize)]
pub(crate) struct Entry {
    title: Text,
    published: Text,
    #[serde(default)]
    category: Vec<Category>,
    link: Vec<Link>,
    #[serde(rename = "media$thumbnail")]
    thumbnail: Option<Thumbnail>,
}

impl Entry {
    #[must_use]
    pub(crate) fn is_series(&self) -> bool {
        self.category.iter().any(|item| item.term == SERIES_LABEL)
    }

    fn path(&self) -> Result<String, SourceError> {
        let link = self
            .link
            .iter()
            .find(|link| link.rel == "alternate")
            .ok_or_else(|| SourceError::Other("entry without an alternate link".to_owned()))?;
        let url = Url::parse(&link.href)
            .map_err(|error| SourceError::Other(format!("invalid entry link: {error}")))?;
        Ok(url.path().to_owned())
    }

    pub(crate) fn to_smanga(&self) -> Result<SManga, SourceError> {
        Ok(SManga {
            url: self.path()?,
            title: Some(self.title.value.clone()),
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .map(|thumb| full_size_image(&thumb.url)),
            ..SManga::default()
        })
    }

    pub(crate) fn to_schapter(&self) -> Result<SChapter, SourceError> {
        Ok(SChapter {
            url: self.path()?,
            name: self.title.value.trim().to_owned(),
            date_upload: parse_date(&self.published.value),
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
struct Text {
    #[serde(rename = "$t")]
    value: String,
}

#[derive(Deserialize)]
struct Category {
    term: String,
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

#[must_use]
pub(crate) fn full_size_image(url: &str) -> String {
    IMAGE_SIZE_RE.as_ref().map_or_else(
        || url.to_owned(),
        |re| re.replace_all(url, "/s1600/").into_owned(),
    )
}

fn parse_date(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_size_image_replaces_the_size_segment() {
        assert_eq!(
            full_size_image("https://blogger.googleusercontent.com/img/x/w280/photo.jpg"),
            "https://blogger.googleusercontent.com/img/x/w280/photo.jpg"
        );
        assert_eq!(
            full_size_image("https://blogger.googleusercontent.com/img/x/s1600-rw/photo.jpg"),
            "https://blogger.googleusercontent.com/img/x/s1600/photo.jpg"
        );
        assert_eq!(
            full_size_image("https://x.test/photo.jpg"),
            "https://x.test/photo.jpg"
        );
    }

    #[test]
    fn parse_date_reads_rfc3339() {
        assert_eq!(
            parse_date("2025-04-09T04:34:00.003+07:00"),
            1_744_148_040_003
        );
        assert_eq!(parse_date("yesterday"), 0);
    }

    #[test]
    fn feed_reports_the_next_page() -> Result<(), serde_json::Error> {
        let feed: FeedResponse = serde_json::from_str(
            r#"{"feed":{"openSearch$totalResults":{"$t":"30"},"openSearch$startIndex":{"$t":"1"},"entry":[{"title":{"$t":"a"},"published":{"$t":"2025-04-09T04:34:00.003+07:00"},"link":[{"rel":"alternate","href":"https://bocchi-manga.blogspot.com/2025/04/29.html"}]}]}}"#,
        )?;
        assert_eq!(feed.feed.next_start_index(), 2);
        assert!(feed.feed.has_next_page());
        assert!(
            !feed
                .feed
                .entry
                .first()
                .expect("expected test fixture entry")
                .is_series()
        );
        Ok(())
    }

    #[test]
    fn entry_maps_to_a_manga_and_a_chapter() -> Result<(), Box<dyn std::error::Error>> {
        let feed: FeedResponse = serde_json::from_str(
            r#"{"feed":{"openSearch$totalResults":{"$t":"1"},"openSearch$startIndex":{"$t":"1"},"entry":[{"title":{"$t":" ตอนที่ 29 "},"published":{"$t":"2025-04-09T04:34:00.003+07:00"},"category":[{"term":"Series"}],"link":[{"rel":"alternate","href":"https://bocchi-manga.blogspot.com/2025/04/29.html"}],"media$thumbnail":{"url":"https://x.test/s72-c/photo.jpg"}}]}}"#,
        )?;
        let entry = feed
            .feed
            .entry
            .first()
            .expect("expected test fixture entry");
        assert!(entry.is_series());
        let manga = entry.to_smanga()?;
        assert_eq!(manga.url, "/2025/04/29.html");
        assert_eq!(manga.title.as_deref(), Some(" ตอนที่ 29 "));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://x.test/s1600/photo.jpg")
        );
        let chapter = entry.to_schapter()?;
        assert_eq!(chapter.name, "ตอนที่ 29");
        assert_eq!(chapter.date_upload, 1_744_148_040_003);
        Ok(())
    }
}
