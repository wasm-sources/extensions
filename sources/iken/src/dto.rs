use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{
    ChapterThumbnail, Page, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED, STATUS_DROPPED,
    STATUS_ONGOING, STATUS_UNKNOWN, STATUS_UPCOMING, SourceError,
};
use ext_common::metadata::comic_type_language;
use regex::Regex;
use scraper::{ElementRef, Html, Node};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("[0-9]+").ok());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchResponse {
    pub posts: Vec<Manga>,
    pub total_count: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PostsResponse {
    pub novel_posts: Vec<NovelPost>,
    pub novel_total_count: usize,
}

#[derive(Deserialize)]
pub(crate) struct NovelPost {
    pub id: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    #[serde(default)]
    pub total_chapter_count: Option<usize>,
    pub post: Manga,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub post: ChapterPost,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPost {
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct PageResponse {
    pub chapter: PageData,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewQuery {
    pub post_id: Option<i32>,
    pub chapter_id: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manga {
    pub id: i32,
    pub slug: String,
    pub post_title: String,
    #[serde(default)]
    pub post_content: Option<String>,
    #[serde(default, rename = "isNovel")]
    pub raw_is_novel: bool,
    #[serde(default)]
    pub featured_image: Option<String>,
    #[serde(default)]
    pub alternative_titles: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub series_type: Option<String>,
    #[serde(default)]
    pub series_status: Option<String>,
    #[serde(default)]
    pub genres: Vec<Genre>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

impl Manga {
    #[must_use]
    pub(crate) fn is_novel(&self) -> bool {
        self.raw_is_novel
            || self
                .series_type
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("novel"))
    }

    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), json!(self.id));
        memo.insert("slug".to_owned(), json!(self.slug));
        SManga {
            url: format!("{}#{}", self.slug, self.id),
            title: Some(self.post_title.clone()),
            thumbnail_url: self.featured_image.clone(),
            author: self.author.clone().filter(|value| !value.is_empty()),
            artist: self.artist.clone().filter(|value| !value.is_empty()),
            description: Some(self.description()),
            alt_titles: self
                .alternative_titles
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .into_iter()
                .collect(),
            genre: Some(self.genre_string()),
            original_language: self
                .series_type
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            status: self.status_code(),
            memo,
            ..SManga::default()
        }
    }

    fn description(&self) -> String {
        let mut out = String::new();
        if let Some(content) = self.post_content.as_deref()
            && !content.is_empty()
        {
            out.push_str(&jsoup_parse_text(&content.replace('\n', "<br>")));
        }
        if let Some(alt) = self.alternative_titles.as_deref()
            && !alt.is_empty()
        {
            out.push_str("\n\nAlternative Names: ");
            out.push_str(alt);
        }
        out.trim().to_owned()
    }

    fn status_code(&self) -> i32 {
        match self.series_status.as_deref() {
            Some("ONGOING" | "MASS_RELEASED") => STATUS_ONGOING,
            Some("COMING_SOON") => STATUS_UPCOMING,
            Some("COMPLETED") => STATUS_COMPLETED,
            Some("CANCELLED") => STATUS_CANCELLED,
            Some("DROPPED") => STATUS_DROPPED,
            _ => STATUS_UNKNOWN,
        }
    }

    fn genre_string(&self) -> String {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let series_label = match self.series_type.as_deref() {
            Some("MANGA") => Some("Manga"),
            Some("MANHUA") => Some("Manhua"),
            Some("MANHWA") => Some("Manhwa"),
            _ => None,
        };
        if let Some(label) = series_label
            && seen.insert(label)
        {
            out.push(label);
        }
        for genre in &self.genres {
            if seen.insert(genre.name.as_str()) {
                out.push(genre.name.as_str());
            }
        }
        out.join(", ")
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct Genre {
    pub id: i32,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    pub id: i32,
    pub slug: String,
    pub number: Value,
    #[serde(default)]
    pub title: Option<String>,
    pub created_at: String,
    #[serde(default = "some_false")]
    pub is_locked: Option<bool>,
    #[serde(default = "some_false")]
    pub is_time_locked: Option<bool>,
    #[serde(default)]
    pub manga_post: Option<MangaPostDto>,
    #[serde(default = "some_zero")]
    pub price: Option<i32>,
    #[serde(rename = "chapterPurchased", default = "some_false")]
    pub purchased: Option<bool>,
    #[serde(default)]
    pub featured_image: Option<String>,
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "serde default for Option<bool> distinguishing absent from null"
)]
const fn some_false() -> Option<bool> {
    Some(false)
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "serde default for Option<i32> distinguishing absent from null"
)]
const fn some_zero() -> Option<i32> {
    Some(0)
}

impl Chapter {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.is_locked == Some(true)
            || self.is_time_locked == Some(true)
            || (self.purchased == Some(false) && self.price != Some(0))
    }

    pub(crate) fn to_schapter(&self, manga_slug: Option<&str>) -> Result<SChapter, SourceError> {
        let prefix = if self.is_locked() { "🔒 " } else { "" };
        let suffix = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(String::new, |title| format!(" - {title}"));
        let series_slug = manga_slug
            .or_else(|| {
                self.manga_post
                    .as_ref()
                    .and_then(|post| post.slug.as_deref())
            })
            .ok_or_else(|| SourceError::Other("missing series slug".to_owned()))?;
        let date_upload =
            DateTime::parse_from_rfc3339(&self.created_at).map_or(0, |dt| dt.timestamp_millis());
        let mut memo = Map::new();
        memo.insert("seriesSlug".to_owned(), json!(series_slug));
        memo.insert("slug".to_owned(), json!(self.slug));
        memo.insert("id".to_owned(), json!(self.id));
        Ok(SChapter {
            url: format!("/series/{series_slug}/{}#{}", self.slug, self.id),
            name: format!("{prefix}Chapter {}{suffix}", self.number),
            date_upload,
            thumbnail: self
                .featured_image
                .as_deref()
                .filter(|url| !url.is_empty())
                .map(|url| ChapterThumbnail {
                    url: url.to_owned(),
                    aspect_ratio: 1.0,
                }),
            memo,
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaPostDto {
    #[serde(default)]
    pub slug: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageData {
    pub images: Vec<PageParseDto>,
    #[serde(default)]
    pub is_permanently_locked: bool,
    #[serde(default)]
    pub is_locked_by_coins: bool,
    #[serde(default)]
    pub is_short_link_locked: bool,
}

#[derive(Deserialize)]
pub(crate) struct PageParseDto {
    pub url: String,
    #[serde(default)]
    pub order: Option<i32>,
}

#[must_use]
pub(crate) fn sort_pages(mut images: Vec<PageParseDto>, sort_by_filename: bool) -> Vec<Page> {
    if sort_by_filename {
        images.sort_by_key(|page| {
            let filename = page.url.rsplit('/').next().unwrap_or(&page.url);
            NUMBER_RE
                .as_ref()
                .and_then(|re| re.find(filename))
                .and_then(|found| found.as_str().parse::<i32>().ok())
                .unwrap_or(i32::MAX)
        });
    } else {
        images.sort_by_key(|page| page.order.unwrap_or(i32::MAX));
    }
    images
        .into_iter()
        .enumerate()
        .map(|(index, page)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(page.url.replace(' ', "%20")),
            music_key: None,
        })
        .collect()
}

fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "br" | "p"
            | "div"
            | "li"
            | "ul"
            | "ol"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "pre"
            | "tr"
            | "td"
            | "th"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "hr"
            | "dd"
            | "dt"
            | "table"
    )
}

fn collect_jsoup_text(el: ElementRef<'_>, out: &mut String) {
    let block = is_block_tag(el.value().name());
    if block {
        out.push(' ');
    }
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect_jsoup_text(child_el, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    if block {
        out.push(' ');
    }
}

#[must_use]
pub(crate) fn jsoup_parse_text(html: &str) -> String {
    let doc = Html::parse_document(html);
    let mut raw = String::new();
    collect_jsoup_text(doc.root_element(), &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsoup_parse_text_inserts_spaces_for_br_and_blocks() {
        assert_eq!(jsoup_parse_text("Hello<br>World"), "Hello World");
        assert_eq!(
            jsoup_parse_text("<p>First</p><p>Second</p>"),
            "First Second"
        );
        assert_eq!(jsoup_parse_text("<b>Bo</b>ld"), "Bold");
    }

    #[test]
    fn chapter_locked_matches_kotlin_defaults_and_nulls() {
        let free: Chapter = serde_json::from_value(json!({
            "id": 1,
            "slug": "ch-1",
            "number": 1,
            "createdAt": "2026-01-01T00:00:00.000Z"
        }))
        .unwrap();
        assert!(!free.is_locked());

        let priced: Chapter = serde_json::from_value(json!({
            "id": 2,
            "slug": "ch-2",
            "number": 2,
            "createdAt": "2026-01-01T00:00:00.000Z",
            "price": 10,
            "chapterPurchased": false
        }))
        .unwrap();
        assert!(priced.is_locked());

        let purchased: Chapter = serde_json::from_value(json!({
            "id": 3,
            "slug": "ch-3",
            "number": 3,
            "createdAt": "2026-01-01T00:00:00.000Z",
            "price": 10,
            "chapterPurchased": true
        }))
        .unwrap();
        assert!(!purchased.is_locked());

        let null_price: Chapter = serde_json::from_value(json!({
            "id": 4,
            "slug": "ch-4",
            "number": 4,
            "createdAt": "2026-01-01T00:00:00.000Z",
            "price": null,
            "chapterPurchased": false
        }))
        .unwrap();
        assert!(null_price.is_locked());
    }

    #[test]
    fn sort_pages_supports_order_and_filename_modes() {
        let images = || {
            vec![
                PageParseDto {
                    url: "https://cdn.example/page 10.jpg".to_owned(),
                    order: Some(1),
                },
                PageParseDto {
                    url: "https://cdn.example/page 2.jpg".to_owned(),
                    order: Some(2),
                },
            ]
        };

        let by_order = sort_pages(images(), false);
        assert_eq!(
            by_order.first().unwrap().image_url.as_deref(),
            Some("https://cdn.example/page%2010.jpg")
        );

        let by_filename = sort_pages(images(), true);
        assert_eq!(
            by_filename.first().unwrap().image_url.as_deref(),
            Some("https://cdn.example/page%202.jpg")
        );
    }

    #[test]
    fn manga_to_smanga_formats_description_genres_and_status() {
        let manga: Manga = serde_json::from_value(json!({
            "id": 42,
            "slug": "test-slug",
            "postTitle": "Test Title",
            "postContent": "<p>Line one</p>\nLine two",
            "alternativeTitles": "Alt One / Alt Two",
            "author": "",
            "artist": "Artist A",
            "seriesType": "MANHWA",
            "seriesStatus": "MASS_RELEASED",
            "genres": [
                {"id": 1, "name": "Manhwa"},
                {"id": 2, "name": "Action"}
            ]
        }))
        .unwrap();
        let smanga = manga.to_smanga();
        assert_eq!(smanga.url, "test-slug#42");
        assert_eq!(smanga.title.as_deref(), Some("Test Title"));
        assert_eq!(smanga.author, None);
        assert_eq!(smanga.artist.as_deref(), Some("Artist A"));
        assert_eq!(
            smanga.description.as_deref(),
            Some("Line one Line two\n\nAlternative Names: Alt One / Alt Two")
        );
        assert_eq!(smanga.genre.as_deref(), Some("Manhwa, Action"));
        assert_eq!(smanga.status, STATUS_ONGOING);
    }
}
