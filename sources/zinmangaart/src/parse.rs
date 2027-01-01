use chrono::DateTime;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{Element, ElementRef, Html};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use url::Url;

use crate::html::{abs_url, jsoup_text, own_text, parse_selector};
use crate::markdown;
use crate::sites::UrlLayout;

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    pub data: ChapterData,
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    pub chapters: Vec<ChapterDto>,
    pub last_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    chapter_name: String,
    chapter_slug: String,
    chapter_num: Option<f32>,
    updated_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn into_chapter(self, slug: &str, layout: UrlLayout) -> SChapter {
        let mut memo = Map::new();
        let url = match layout {
            UrlLayout::MangaSlugChapterSlug => {
                memo.insert("mangaSlug".to_owned(), Value::String(slug.to_owned()));
                self.chapter_slug
            }
            UrlLayout::LegacyMangaPathChapterPath => {
                format!("/manga/{slug}/{}", self.chapter_slug)
            }
            UrlLayout::LegacyMangaPathChapterSlug => {
                memo.insert(
                    "mangaPath".to_owned(),
                    Value::String(format!("/manga/{slug}")),
                );
                self.chapter_slug
            }
        };
        SChapter {
            url,
            name: self.chapter_name,
            chapter_number: self.chapter_num.unwrap_or(-1.0),
            date_upload: self
                .updated_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            scanlator: None,
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct MangaJsonLd {
    #[serde(rename = "@type")]
    kind: Option<String>,
    author: Option<Vec<Author>>,
}

#[derive(Deserialize)]
struct Author {
    name: Option<String>,
}

fn unescape_entities(text: &str) -> String {
    let fragment = Html::parse_fragment(&format!("<textarea>_{}", text.replace('<', "&lt;")));
    let joined = fragment.root_element().text().collect::<String>();
    joined.strip_prefix('_').unwrap_or(&joined).to_owned()
}

pub(crate) fn manga_path(slug: &str, layout: UrlLayout) -> String {
    match layout {
        UrlLayout::MangaSlugChapterSlug => slug.to_owned(),
        UrlLayout::LegacyMangaPathChapterPath | UrlLayout::LegacyMangaPathChapterSlug => {
            format!("/manga/{slug}")
        }
    }
}

pub(crate) fn manga_slug(url: &Url) -> Option<String> {
    url.path_segments()?.nth(1).map(|slug| {
        percent_encoding::percent_decode_str(slug)
            .decode_utf8_lossy()
            .into_owned()
    })
}

fn manga_from_element(
    element: ElementRef<'_>,
    base: &Url,
    layout: UrlLayout,
) -> Result<SManga, SourceError> {
    let link = element
        .select(&parse_selector(".post-title a, .widget-title a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let url = Url::parse(&abs_url(base, link, "href"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let slug =
        manga_slug(&url).ok_or_else(|| SourceError::Other("missing manga slug".to_owned()))?;
    let thumbnail_url = element.select(&parse_selector("img")?).next().map(|image| {
        ["data-backup", "data-src", "src"]
            .into_iter()
            .map(|attr| abs_url(base, image, attr))
            .find(|url| !url.trim().is_empty())
            .unwrap_or_default()
    });
    Ok(SManga {
        url: manga_path(&slug, layout),
        title: Some(jsoup_text(link)),
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
    layout: UrlLayout,
) -> Result<MangasPage, SourceError> {
    let mangas = doc
        .select(&parse_selector(
            "div.page-item-detail, div.c-tabs-item__content",
        )?)
        .map(|element| manga_from_element(element, base, layout))
        .collect::<Result<_, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&parse_selector("a[aria-label='Next' i]")?)
            .next()
            .is_some(),
    })
}

fn nonempty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn summary_field(doc: &Html, scope: &str, label: &str) -> Result<Option<String>, SourceError> {
    let heading = parse_selector(".summary-heading h5")?;
    let content = parse_selector(".summary-content")?;
    let items = parse_selector(&format!("{scope} .post-content_item"))?;
    Ok(doc
        .select(&items)
        .filter(|item| {
            item.select(&heading)
                .any(|element| own_text(element).to_lowercase().contains(label))
        })
        .find_map(|item| item.select(&content).next())
        .map(jsoup_text)
        .and_then(nonempty))
}

fn author(doc: &Html) -> Result<Option<String>, SourceError> {
    let scripts = parse_selector("script[type='application/ld+json']")?;
    let authors = doc
        .select(&scripts)
        .filter_map(|element| {
            serde_json::from_str::<MangaJsonLd>(&element.text().collect::<String>()).ok()
        })
        .find(|item| item.kind.as_deref() == Some("Book"))
        .and_then(|item| item.author)
        .map(|authors| {
            authors
                .into_iter()
                .filter_map(|author| author.name)
                .map(|name| unescape_entities(&name))
                .collect::<Vec<_>>()
                .join(", ")
        });
    Ok(authors.and_then(nonempty))
}

pub(crate) fn parse_details(
    mut manga: SManga,
    doc: &Html,
    base: &Url,
    layout: UrlLayout,
) -> Result<SManga, SourceError> {
    manga.title = Some(
        doc.select(&parse_selector("div.post-title h1")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?,
    );
    manga.thumbnail_url = doc
        .select(&parse_selector(".summary_image img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    manga.author = author(doc)?;
    let related = doc
        .select(&parse_selector(".related-manga .related-reading-wrap")?)
        .map(|element| {
            manga_from_element(element, base, layout).map(|related| json!({
                "url": related.url, "title": related.title, "thumbnailUrl": related.thumbnail_url,
            }))
        })
        .collect::<Result<Vec<Value>, _>>()?;
    let mut memo = Map::new();
    memo.insert("relatedMangas".to_owned(), Value::Array(related));
    manga.memo = memo;
    manga.genre = nonempty(
        doc.select(&parse_selector(".tab-summary .genres-content a")?)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.status = match summary_field(doc, ".post-status", "status")?
        .map(|text| text.to_lowercase())
        .as_deref()
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("drop") => 5,
        _ => 0,
    };
    let plot = doc
        .select(&parse_selector(
            ".description-summary .summary__content h3",
        )?)
        .find(|element| own_text(*element).to_lowercase().contains("main plot"))
        .and_then(|element| element.next_sibling_element())
        .filter(|element| {
            !matches!(
                jsoup_text(*element).as_str(),
                "No synopsis available" | "N/A"
            )
        });
    let rating = doc
        .select(&parse_selector("#averagerate")?)
        .next()
        .and_then(|element| jsoup_text(element).parse().ok());
    let votes = doc
        .select(&parse_selector("#countrate")?)
        .next()
        .and_then(|element| jsoup_text(element).parse().ok());
    manga.description = markdown::description(
        plot,
        base,
        rating,
        votes,
        summary_field(doc, "", "view")?,
        summary_field(doc, ".post-status", "release")?,
        summary_field(doc, ".tab-summary", "alternative")?,
    );
    Ok(manga)
}

pub(crate) fn parse_genres(doc: &Html, base: &Url) -> Result<Vec<(String, String)>, SourceError> {
    Ok(doc
        .select(&parse_selector(".menu-item-object-wp-manga-genre a")?)
        .map(|link| {
            let href = abs_url(base, link, "href");
            (
                jsoup_text(link),
                href.rsplit('/').next().unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    doc.select(&parse_selector(".reading-content .page-break img")?)
        .enumerate()
        .map(|(index, image)| {
            Ok(Page {
                index: i32::try_from(index)
                    .map_err(|error| SourceError::Other(error.to_string()))?,
                url: String::new(),
                image_url: Some(abs_url(base, image, "src")),
                music_key: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_conversion_preserves_all_three_storage_layouts() {
        let chapter = || {
            serde_json::from_value::<ChapterDto>(json!({
                "chapter_name": "Chapter 8",
                "chapter_slug": "chapter-8",
                "updated_at": "1970-01-01T01:00:03+01:00",
            }))
            .unwrap()
        };
        let legacy_slug = chapter().into_chapter("story", UrlLayout::LegacyMangaPathChapterSlug);
        assert_eq!(legacy_slug.url, "chapter-8");
        assert_eq!(*legacy_slug.memo.get("mangaPath").unwrap(), "/manga/story");
        assert_eq!(legacy_slug.date_upload, 3000);
        assert_eq!(legacy_slug.chapter_number.to_bits(), (-1.0_f32).to_bits());
        let legacy_path = chapter().into_chapter("story", UrlLayout::LegacyMangaPathChapterPath);
        assert_eq!(legacy_path.url, "/manga/story/chapter-8");
        assert!(legacy_path.memo.is_empty());
        let modern = chapter().into_chapter("story", UrlLayout::MangaSlugChapterSlug);
        assert_eq!(modern.url, "chapter-8");
        assert_eq!(*modern.memo.get("mangaSlug").unwrap(), "story");
    }

    #[test]
    fn decoded_slugs_and_entities_follow_the_original() {
        let url = Url::parse("https://example.org/manga/t%C3%A9st%2F1+2").unwrap();
        assert_eq!(manga_slug(&url).as_deref(), Some("tést/1+2"));
        assert_eq!(unescape_entities("A &amp; B &lt;x&gt;"), "A & B <x>");
    }
}
