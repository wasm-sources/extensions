use chrono::{DateTime, Local, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use scraper::Html;
use serde::Deserialize;

use crate::html::{first, regex, required};

#[derive(Deserialize)]
pub(crate) struct Blogger {
    pub feed: Option<Feed>,
}

#[derive(Deserialize)]
pub(crate) struct Feed {
    #[serde(rename = "openSearch$totalResults")]
    total_results: Option<FeedText>,
    entry: Option<Vec<Entry>>,
}

impl Feed {
    pub(crate) fn total(&self) -> usize {
        self.total_results
            .as_ref()
            .and_then(|value| value.text.parse().ok())
            .unwrap_or_default()
    }

    pub(crate) fn entries(self) -> Vec<Entry> {
        self.entry.unwrap_or_default()
    }
}

#[derive(Deserialize)]
pub(crate) struct Entry {
    title: Option<FeedText>,
    published: Option<FeedText>,
    updated: Option<FeedText>,
    category: Option<Vec<Label>>,
    link: Option<Vec<Link>>,
    content: Option<FeedText>,
    #[serde(rename = "media$thumbnail")]
    thumbnail: Option<Thumbnail>,
}

#[derive(Deserialize)]
struct FeedText {
    #[serde(rename = "$t")]
    text: String,
}

#[derive(Deserialize)]
struct Label {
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

impl Entry {
    pub(crate) fn labels(&self) -> impl Iterator<Item = &str> {
        self.category
            .iter()
            .flatten()
            .map(|label| label.term.as_str())
    }

    pub(crate) fn title(&self) -> Result<&str, SourceError> {
        required(
            self.title.as_ref().map(|value| value.text.as_str()),
            "post title",
        )
    }

    pub(crate) fn content(&self) -> Result<&str, SourceError> {
        required(
            self.content.as_ref().map(|value| value.text.as_str()),
            "post content",
        )
    }

    fn url(&self, base: &str) -> Result<String, SourceError> {
        let link = required(
            self.link
                .iter()
                .flatten()
                .find(|link| link.rel == "alternate"),
            "alternate post link",
        )?;
        Ok(link
            .href
            .split_once(base)
            .map_or(link.href.as_str(), |(_, path)| path)
            .to_owned())
    }

    pub(crate) fn manga(&self, base: &str) -> Result<SManga, SourceError> {
        let thumbnail = if let Some(thumb) = &self.thumbnail {
            cover_thumbnail(&thumb.url)?
        } else {
            let document = Html::parse_document(self.content()?);
            required(first(document.root_element(), "img")?, "post image")?
                .attr("src")
                .unwrap_or_default()
                .to_owned()
        };
        Ok(SManga {
            url: self.url(base)?,
            title: Some(self.title()?.to_owned()),
            thumbnail_url: Some(thumbnail),
            ..SManga::default()
        })
    }

    pub(crate) fn chapter(
        &self,
        base: &str,
        prefer_updated: bool,
    ) -> Result<SChapter, SourceError> {
        let (first, second) = if prefer_updated {
            (&self.updated, &self.published)
        } else {
            (&self.published, &self.updated)
        };
        let date = first
            .as_ref()
            .or(second.as_ref())
            .map_or("", |value| value.text.trim());
        Ok(SChapter {
            url: self.url(base)?,
            name: self.title()?.to_owned(),
            chapter_number: -1.0,
            number: Some("nan".to_owned()),
            date_upload: parse_date(date),
            ..SChapter::default()
        })
    }
}

fn parse_date(date: &str) -> i64 {
    if let Some(day) = NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .and_then(|time| Local.from_local_datetime(&time).earliest())
        .map(|time| time.timestamp_millis())
        .filter(|millis| *millis > 0)
    {
        return day;
    }
    DateTime::parse_from_rfc3339(date).map_or(0, |time| time.timestamp_millis())
}

fn cover_thumbnail(url: &str) -> Result<String, SourceError> {
    let sized = regex(r"/s.+?-c/")?.replace_all(url, "/w600/");
    if let Some((prefix, suffix)) = sized.rsplit_once("=s")
        && suffix.ends_with("-c")
        && suffix.len() > 2
    {
        return Ok(format!("{prefix}=w600"));
    }
    Ok(sized.into_owned())
}

pub(crate) fn manga_list(feed: Option<Feed>, base: &str) -> Result<MangasPage, SourceError> {
    let mut mangas = feed
        .map_or_else(Vec::new, Feed::entries)
        .iter()
        .map(|entry| entry.manga(base))
        .collect::<Result<Vec<_>, _>>()?;
    let has_next_page = mangas.len() == 21;
    if has_next_page {
        mangas.pop();
    }
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_blogger_thumbnail_sizes() {
        assert_eq!(
            cover_thumbnail("https://example.org/s72-c/a.jpg").unwrap(),
            "https://example.org/w600/a.jpg"
        );
        assert_eq!(
            cover_thumbnail("https://example.org/a=s1-c=s72-c").unwrap(),
            "https://example.org/a=s1-c=w600"
        );
        assert_eq!(
            cover_thumbnail("https://example.org/a=s72").unwrap(),
            "https://example.org/a=s72"
        );
    }

    #[test]
    fn uses_the_offset_from_blogger_timestamps() {
        assert_eq!(
            parse_date("2025-01-01T04:30:00.000-03:30"),
            parse_date("2025-01-01T08:00:00Z")
        );
        assert_eq!(parse_date("invalid"), 0);
    }
}
