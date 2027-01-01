use chrono::DateTime;
use ext_common::api::{SChapter, SourceError};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

#[derive(Deserialize)]
pub(crate) struct BloggerFeedResponse {
    feed: BloggerFeed,
}

#[derive(Deserialize)]
struct BloggerFeed {
    entry: Vec<BloggerEntry>,
}

#[derive(Deserialize)]
struct BloggerEntry {
    title: TextField,
    published: TextField,
    link: Vec<BloggerLink>,
    author: Vec<BloggerAuthor>,
}

#[derive(Deserialize)]
struct BloggerLink {
    rel: String,
    href: String,
}

#[derive(Deserialize)]
struct BloggerAuthor {
    name: TextField,
}

#[derive(Deserialize)]
struct TextField {
    #[serde(rename = "$t")]
    text: String,
}

impl BloggerFeedResponse {
    pub(crate) fn into_chapters(self) -> Result<Vec<SChapter>, SourceError> {
        self.feed
            .entry
            .into_iter()
            .map(BloggerEntry::into_chapter)
            .collect()
    }
}

impl BloggerEntry {
    fn into_chapter(self) -> Result<SChapter, SourceError> {
        let href = self
            .link
            .iter()
            .find(|link| link.rel == "alternate")
            .map(|link| link.href.as_str())
            .ok_or_else(|| SourceError::Other("feed entry has no alternate link".to_owned()))?;
        let path = Url::parse(href)
            .map_err(|error| SourceError::Other(format!("invalid link {href}: {error}")))?
            .path()
            .to_owned();
        Ok(SChapter {
            url: path,
            name: format!("{}\u{200F}", self.title.text.trim()),
            chapter_number: -1.0,
            date_upload: DateTime::parse_from_rfc3339(&self.published.text)
                .map_or(0, |date| date.timestamp_millis()),
            scanlator: self.author.first().map(|author| author.name.text.clone()),
            memo: Map::new(),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_become_chapters_with_the_path_and_author() {
        let json = r#"{
            "feed": {"entry": [{
                "title": {"$t": "  Chapter 1  "},
                "published": {"$t": "2020-01-02T03:04:05.006+03:00"},
                "link": [
                    {"rel": "replies", "href": "https://example.com/feed/comments"},
                    {"rel": "alternate", "href": "https://example.com/2020/01/02.html"}
                ],
                "author": [{"name": {"$t": "Someone"}}]
            }]}
        }"#;
        let feed: BloggerFeedResponse = serde_json::from_str(json).unwrap();
        let chapters = feed.into_chapters().unwrap();
        assert_eq!(chapters.first().unwrap().url, "/2020/01/02.html");
        assert_eq!(chapters.first().unwrap().name, "Chapter 1\u{200F}");
        assert_eq!(
            chapters.first().unwrap().scanlator.as_deref(),
            Some("Someone")
        );
        assert_eq!(chapters.first().unwrap().date_upload, 1_577_923_445_006);
    }

    #[test]
    fn a_feed_without_entries_fails() {
        let json = r#"{"feed": {"id": {"$t": "x"}}}"#;
        let feed: Result<BloggerFeedResponse, _> = serde_json::from_str(json);
        assert!(feed.is_err());
    }
}
