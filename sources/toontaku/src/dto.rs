use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use regex::Regex;
use scraper::{Html, Node};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesList {
    pub series: Vec<Series>,
    pub page: i32,
    pub total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Series {
    slug: String,
    title: String,
    cover_image_url: Option<String>,
}

impl From<Series> for SManga {
    fn from(series: Series) -> Self {
        listing(series.slug, series.title, series.cover_image_url)
    }
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetails {
    pub series: Details,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    id: String,
    slug: String,
    title: String,
    cover_image_url: Option<String>,
    description: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    #[serde(default)]
    alternative_titles: Vec<String>,
    #[serde(default)]
    genres: Vec<Genre>,
}

impl From<Details> for SManga {
    fn from(details: Details) -> Self {
        let kind = details.kind.to_lowercase();
        let mut chars = kind.chars();
        let kind: String = chars
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .chain(chars)
            .collect();
        let genres = std::iter::once(kind)
            .chain(details.genres.into_iter().map(|genre| genre.name))
            .collect::<Vec<_>>();
        let genre = genres.join(", ");
        let description = description(details.description.as_deref(), &details.alternative_titles);
        let status = match details.status.as_str() {
            "DEVAM_EDIYOR" => 1,
            "TAMAMLANDI" | "SONLANDI" => 2,
            "DURAKLADI" => 6,
            "BIRAKILDI" => 7,
            _ => 0,
        };
        Self {
            genres,
            original_language: ext_common::metadata::comic_type_language(&details.kind)
                .map(str::to_owned),
            alt_titles: details.alternative_titles,
            genre: Some(genre),
            description,
            status,
            memo: Map::from_iter([("id".to_owned(), Value::String(details.id))]),
            ..listing(details.slug, details.title, details.cover_image_url)
        }
    }
}

#[derive(Deserialize)]
struct Genre {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Latest {
    pub items: Vec<LatestChapter>,
    pub next_cursor: Option<String>,
    pub is_end: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestChapter {
    series_slug: String,
    series_title: String,
    cover_url: Option<String>,
    pub content_kind: String,
}

impl From<LatestChapter> for SManga {
    fn from(chapter: LatestChapter) -> Self {
        listing(chapter.series_slug, chapter.series_title, chapter.cover_url)
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    id: String,
    #[serde(rename = "chapterNumber")]
    number: f64,
    title: Option<String>,
    can_read: bool,
    published_at: String,
}

impl Chapter {
    pub(crate) fn into_chapter(self, slug: &str) -> SChapter {
        let number = self.number.to_string();
        let prefix = if self.can_read { "" } else { "🔒 " };
        let mut name = format!("{prefix}Bölüm {number}");
        if let Some(title) = self.title
            && !title
                .get(..8)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Chapter "))
        {
            name.push_str(" - ");
            name.push_str(&title);
        }
        SChapter {
            url: self.id,
            name,
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            content_access: if self.can_read {
                ext_common::api::ContentAccess::Open
            } else {
                ext_common::api::ContentAccess::Locked
            },
            chapter_number: self.number.to_string().parse().unwrap_or(-1.0),
            date_upload: parse_date(&self.published_at),
            memo: Map::from_iter([
                ("slug".to_owned(), Value::String(slug.to_owned())),
                ("number".to_owned(), Value::String(number)),
                ("locked".to_owned(), Value::Bool(!self.can_read)),
            ]),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reader {
    pub image_urls: Vec<String>,
}

fn listing(slug: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url: slug,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    }
}

fn parse_date(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

static PARAGRAPH_GAP: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?-u:\s*\n\s*\n\s*)").ok());

fn description(html: Option<&str>, alternative_titles: &[String]) -> Option<String> {
    let mut description = html.map_or_else(String::new, |html| {
        let fragment = Html::parse_fragment(html);
        let mut text = String::new();
        for node in fragment.root_element().descendants() {
            match node.value() {
                Node::Text(raw) => {
                    if !node
                        .parent()
                        .and_then(|node| node.value().as_element())
                        .is_some_and(|element| matches!(element.name(), "script" | "style"))
                    {
                        text.push_str(raw);
                    }
                }
                Node::Element(element) if element.name() == "br" => text.push('\n'),
                Node::Document
                | Node::Fragment
                | Node::Doctype(_)
                | Node::Comment(_)
                | Node::Element(_)
                | Node::ProcessingInstruction(_) => {}
            }
        }
        if let Some(gap) = PARAGRAPH_GAP.as_ref() {
            text = gap.replace_all(&text, "\n\n").into_owned();
        }
        text.trim().to_owned()
    });
    if !alternative_titles.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Alternatif isimler: ");
        description.push_str(&alternative_titles.join(", "));
    }
    (!description.trim().is_empty()).then_some(description)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_preserve_offsets_and_milliseconds() {
        assert_eq!(parse_date("1970-01-01T01:00:02.123456+01:00"), 2123);
        assert_eq!(parse_date("1970-01-01T01:00:02"), 0);
    }

    #[test]
    fn description_preserves_breaks_without_inserting_paragraph_boundaries() {
        assert_eq!(
            description(
                Some("<p>A &amp; B<br> line</p><p>end<br> \n <br> next</p>"),
                &["Another title".to_owned()]
            )
            .as_deref(),
            Some("A & B\n lineend\n\nnext\n\nAlternatif isimler: Another title")
        );
    }
}
