use std::collections::HashMap;
use std::fmt::Write;
use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{ChapterThumbnail, ExtraInfo, SChapter, SManga};
use ext_common::metadata::{comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) const FORMAT_MEMO: &str = "format";

const DAY_MS: i64 = 86_400_000;

static P_SELECTOR: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("p").ok());

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TokenPayloadDto {
    pub token: Option<String>,
    pub expires_at: Option<String>,
}

impl TokenPayloadDto {
    #[must_use]
    pub(crate) fn is_expired(&self, now_ms: i64) -> bool {
        let expired_time = self
            .expires_at
            .as_deref()
            .and_then(parse_iso_millis)
            .map_or(0, |ms| ms.saturating_sub(DAY_MS));
        now_ms > expired_time
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ErrorsDto {
    #[serde(default)]
    pub errors: Option<Vec<ErrorMessageDto>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ErrorMessageDto {
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct QuerySearchDto {
    #[serde(default)]
    pub data: Vec<SeriesDto>,
    pub meta: Option<PageMetaDto>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PageMetaDto {
    pub current_page: i32,
    pub last_page: i32,
}

impl PageMetaDto {
    #[must_use]
    pub(crate) const fn has_next_page(&self) -> bool {
        self.current_page < self.last_page
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SeriesDto {
    pub id: i32,
    #[serde(rename = "series_slug")]
    pub slug: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub studio: Option<String>,
    pub status: Option<String>,
    #[serde(default)]
    pub thumbnail: String,
    pub title: String,
    #[serde(default)]
    pub tags: Option<Vec<TagDto>>,
    pub alternative_names: Option<String>,
    pub rating: Option<f64>,
    pub ratings_count: Option<i32>,
    pub release_schedule: Option<HashMap<String, bool>>,
    pub release_year: Option<String>,
    pub badge: Option<String>,
}

impl SeriesDto {
    #[must_use]
    pub(crate) fn format(&self) -> &'static str {
        let badge = self
            .badge
            .as_deref()
            .map_or_default(|s| s.trim().to_lowercase());
        if badge.starts_with("douj") {
            "Doujinshi"
        } else if badge == "manga" {
            "Manga"
        } else {
            "Manhwa"
        }
    }

    #[must_use]
    pub(crate) fn to_smanga(
        &self,
        cdn_url: &str,
        cover_path: &str,
        manga_sub_directory: &str,
        format: &str,
        rating_max: i32,
    ) -> SManga {
        let mut genres: Vec<String> = self
            .tags
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|tag| tag.name.clone())
            .collect();
        genres.sort();
        genres.push(format.to_owned());

        let thumbnail_url = (!self.thumbnail.is_empty())
            .then(|| to_absolute_url(&self.thumbnail, cdn_url, cover_path));

        let mut memo = Map::new();
        memo.insert(FORMAT_MEMO.to_owned(), Value::String(format.to_owned()));

        let mut alt_titles = Vec::new();
        if let Some(alt_raw) = &self.alternative_names {
            for part in alt_raw.split(['|', '\n']) {
                let trimmed = part.trim();
                if !trimmed.is_empty()
                    && !trimmed.eq_ignore_ascii_case(self.title.trim())
                    && !alt_titles.iter().any(|existing| existing == trimmed)
                {
                    alt_titles.push(trimmed.to_owned());
                }
            }
        }
        let mut extra_info = Vec::new();
        if let Some(days) = self.update_days() {
            extra_info.push(ExtraInfo {
                label: "Updates".to_owned(),
                value: days,
            });
        }
        if let Some(year) = self
            .release_year
            .as_deref()
            .map(str::trim)
            .filter(|y| !y.is_empty())
        {
            extra_info.push(ExtraInfo {
                label: "Released".to_owned(),
                value: year.to_owned(),
            });
        }

        SManga {
            url: format!("/{manga_sub_directory}/{}#{}", self.slug, self.id),
            title: Some(self.title.clone()),
            artist: self.studio.as_deref().and_then(to_credit_or_null),
            author: self.author.as_deref().and_then(to_credit_or_null),
            description: Some(self.build_description()),
            genre: Some(genres.join(", ")),
            status: self.status.as_deref().map_or(0, status_to_code),
            thumbnail_url,
            initialized: false,
            memo,
            alt_titles,
            original_language: self
                .badge
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            rating: self.rating.and_then(|value| {
                rating_from_scale(value, f64::from(rating_max), self.ratings_count)
            }),
            extra_info,
            ..SManga::default()
        }
    }

    fn update_days(&self) -> Option<String> {
        if self.status.as_deref() != Some("Ongoing") {
            return None;
        }
        let schedule = self.release_schedule.as_ref()?;
        let mut days: Vec<(u8, &'static str)> = schedule
            .iter()
            .filter(|(_, enabled)| **enabled)
            .filter_map(|(key, _)| weekday_entry(key))
            .collect();
        if days.is_empty() {
            return None;
        }
        days.sort_by_key(|(order, _)| *order);
        Some(
            days.into_iter()
                .map(|(_, label)| label)
                .collect::<Vec<_>>()
                .join(", "),
        )
    }

    fn build_description(&self) -> String {
        let mut out = String::new();

        if let Some(raw) = &self.description {
            let parsed = parse_html_description(raw);
            if !parsed.is_empty() && parsed != "-" {
                out.push_str(&parsed);
            }
        }

        let info = self.build_info_lines();
        if !info.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&info.join("\n"));
        }

        if let Some(alt_raw) = &self.alternative_names {
            let alt_names: Vec<&str> = alt_raw
                .split('|')
                .map(str::trim)
                .filter(|name| !name.is_empty() && *name != self.title)
                .collect();
            if !alt_names.is_empty() {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str("Alternative names:\n");
                for (index, name) in alt_names.iter().enumerate() {
                    if index > 0 {
                        out.push('\n');
                    }
                    let _formatted = write!(out, "- {name}");
                }
            }
        }

        out
    }

    fn build_info_lines(&self) -> Vec<String> {
        let mut info = Vec::new();
        if let Some(rating) = self.rating {
            let mut line = format!("Rating: {rating:.2}");
            if let Some(count) = self.ratings_count {
                let _formatted = write!(line, " ({count} ratings)");
            }
            info.push(line);
        }
        if self.status.as_deref() == Some("Ongoing")
            && let Some(schedule) = &self.release_schedule
        {
            let mut days: Vec<(u8, &'static str)> = schedule
                .iter()
                .filter(|(_, enabled)| **enabled)
                .filter_map(|(key, _)| weekday_entry(key))
                .collect();
            days.sort_by_key(|(order, _)| *order);
            if !days.is_empty() {
                let names: Vec<&str> = days.into_iter().map(|(_, name)| name).collect();
                info.push(format!("Updates: {}", names.join(", ")));
            }
        }
        if let Some(year) = &self.release_year
            && !year.trim().is_empty()
        {
            info.push(format!("Released: {year}"));
        }
        info
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct TagDto {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChapterPayloadDto {
    pub data: Vec<ChapterDto>,
    pub meta: PageMetaDto,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChapterDto {
    pub id: i32,
    #[serde(rename = "chapter_name")]
    pub name: String,
    #[serde(rename = "chapter_title")]
    pub title: Option<String>,
    #[serde(rename = "chapter_slug")]
    pub slug: String,
    pub created_at: Option<String>,
    pub price: Option<i32>,
    pub thumbnail: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(
        &self,
        series_slug: &str,
        manga_sub_directory: &str,
        cdn_url: &str,
        cover_path: &str,
    ) -> SChapter {
        let mut name = self.name.trim().to_owned();
        if let Some(title) = &self.title {
            let _formatted = write!(name, " - {}", title.trim());
        }
        if self.price != Some(0) {
            name.push_str(" \u{1F512}");
        }

        let date_upload = self
            .created_at
            .as_deref()
            .and_then(parse_iso_millis)
            .unwrap_or(0);

        SChapter {
            url: format!(
                "/{manga_sub_directory}/{series_slug}/{}#{}",
                self.slug, self.id
            ),
            name,
            date_upload,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            thumbnail: self
                .thumbnail
                .as_deref()
                .filter(|t| !t.is_empty())
                .and_then(|t| {
                    ChapterThumbnail::clamped(to_absolute_url(t, cdn_url, cover_path), 5.0 / 3.0)
                }),
            ..Default::default()
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct PagePayloadDto {
    pub chapter: PageDto,
    #[serde(default)]
    pub paywall: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PageDto {
    pub chapter_data: Option<PageDataDto>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PageDataDto {
    #[serde(default)]
    pub images: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct GenreDto {
    pub id: i32,
    pub name: String,
}

#[must_use]
pub(crate) fn to_absolute_url(path: &str, cdn_url: &str, cover_path: &str) -> String {
    if path.starts_with("https://") || path.starts_with("http://") {
        path.to_owned()
    } else {
        format!("{cdn_url}/{cover_path}{path}")
    }
}

#[must_use]
pub(crate) fn parse_iso_millis(input: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(input)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn to_credit_or_null(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && trimmed != "-").then(|| trimmed.to_owned())
}

fn status_to_code(status: &str) -> i32 {
    match status {
        "Ongoing" => 1,
        "Completed" | "Finished" => 2,
        "Dropped" => 5,
        "Hiatus" => 6,
        _ => 0,
    }
}

fn weekday_entry(key: &str) -> Option<(u8, &'static str)> {
    match key {
        "mon" => Some((1, "Monday")),
        "tue" => Some((2, "Tuesday")),
        "wed" => Some((3, "Wednesday")),
        "thu" => Some((4, "Thursday")),
        "fri" => Some((5, "Friday")),
        "sat" => Some((6, "Saturday")),
        "sun" => Some((7, "Sunday")),
        _ => None,
    }
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => raw.push_str(text),
            Node::Element(element) if is_block_or_br(element.name()) => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_block_or_br(tag: &str) -> bool {
    matches!(
        tag,
        "br" | "p"
            | "div"
            | "li"
            | "ul"
            | "ol"
            | "blockquote"
            | "tr"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}

#[must_use]
pub(crate) fn parse_html_description(raw: &str) -> String {
    let doc = Html::parse_fragment(raw);
    if let Some(sel) = P_SELECTOR.as_ref() {
        let paragraphs: Vec<String> = doc.select(sel).map(jsoup_text).collect();
        let joined = paragraphs.join("\n\n");
        if !joined.is_empty() {
            return joined;
        }
    }
    jsoup_text(doc.root_element()).replace('\n', "\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_description_joins_paragraphs_and_falls_back() {
        assert_eq!(
            parse_html_description("<p>First  line</p><p>Second\nline</p>"),
            "First line\n\nSecond line"
        );
        assert_eq!(
            parse_html_description("<p>Hello!<br>World<br>Again</p>"),
            "Hello! World Again"
        );
        assert_eq!(parse_html_description("Plain   text"), "Plain text");
        assert_eq!(parse_html_description("<p></p>Fallback"), "Fallback");
    }

    #[test]
    fn format_maps_badges_like_kotlin() {
        let make = |badge: Option<&str>| SeriesDto {
            id: 1,
            slug: "s".to_owned(),
            author: None,
            description: None,
            studio: None,
            status: None,
            thumbnail: String::new(),
            title: "T".to_owned(),
            tags: None,
            alternative_names: None,
            rating: None,
            ratings_count: None,
            release_schedule: None,
            release_year: None,
            badge: badge.map(str::to_owned),
        };
        assert_eq!(make(Some("DOUJINSHI")).format(), "Doujinshi");
        assert_eq!(make(Some(" Doujinhsi ")).format(), "Doujinshi");
        assert_eq!(make(Some("MANGA")).format(), "Manga");
        assert_eq!(make(Some("Manhwa")).format(), "Manhwa");
        assert_eq!(make(None).format(), "Manhwa");
    }

    #[test]
    fn chapter_formats_title_lock_and_timestamp() {
        let dto = ChapterDto {
            id: 42,
            name: " Chapter 1 ".to_owned(),
            title: Some(" Pilot ".to_owned()),
            slug: "chapter-1".to_owned(),
            created_at: Some("2026-01-02T03:04:05.678Z".to_owned()),
            price: Some(10),
            thumbnail: None,
        };
        let chapter = dto.to_schapter("my-series", "series", "https://cdn.example", "covers");
        assert_eq!(chapter.name, "Chapter 1 - Pilot \u{1F512}");
        assert_eq!(chapter.url, "/series/my-series/chapter-1#42");
        assert_eq!(chapter.date_upload, 1_767_323_045_678);
    }

    #[test]
    fn token_expiry_subtracts_one_day() {
        let token = TokenPayloadDto {
            token: Some("abc".to_owned()),
            expires_at: Some("2026-01-02T00:00:00.000Z".to_owned()),
        };
        let exact_minus_day = parse_iso_millis("2026-01-01T00:00:00.000Z").unwrap();
        assert!(!token.is_expired(exact_minus_day));
        assert!(token.is_expired(exact_minus_day + 1));
    }
}
