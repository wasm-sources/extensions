use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga, SourceError};
use percent_encoding::percent_decode_str;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

use crate::{HOST, markdown};

static THUMBNAIL_SIZE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-[0-9]+x[0-9]+(\.[A-Za-z0-9_]+)$").ok());

#[derive(Clone, Copy)]
pub(crate) enum ListKind {
    Listing,
    Related,
}

pub(crate) struct Document {
    pub html: Html,
    location: Url,
    base: Url,
}

impl Document {
    pub(crate) fn new(html: Html, location: &str) -> Result<Self, SourceError> {
        let location = Url::parse(location).map_err(other)?;
        let base = html
            .select(&selector("base[href]")?)
            .next()
            .and_then(|el| el.attr("href"))
            .and_then(|href| location.join(href).ok())
            .unwrap_or_else(|| location.clone());
        Ok(Self {
            html,
            location,
            base,
        })
    }

    pub(crate) fn first(&self, query: &str) -> Result<Option<ElementRef<'_>>, SourceError> {
        Ok(self.html.select(&selector(query)?).next())
    }

    pub(crate) fn abs_url(&self, el: ElementRef<'_>, attr: &str) -> String {
        let Some(value) = el.attr(attr).map(str::trim) else {
            return String::new();
        };
        resolve(&self.base, value)
    }

    pub(crate) fn list(&self, kind: ListKind) -> Result<Vec<SManga>, SourceError> {
        let query = match kind {
            ListKind::Listing => {
                ".post:not(.sticky):not(.category-gay-movies):not(.category-yaoi-anime) > div > a"
            }
            ListKind::Related => {
                "#related .post:not(.category-gay-movies):not(.category-yaoi-anime) > div > a"
            }
        };
        let image = selector("img")?;
        self.html
            .select(&selector(query)?)
            .map(|el| {
                let title = attribute(el, "title").ok_or_else(missing_element)?;
                let thumbnail_url = el.select(&image).next().map(|img| {
                    let url = self.abs_url(img, "src");
                    if let Some(regex) = THUMBNAIL_SIZE.as_ref() {
                        regex.replace(&url, "$1").into_owned()
                    } else {
                        url
                    }
                });
                Ok(SManga {
                    url: without_domain(&self.abs_url(el, "href")),
                    title: Some(title.to_owned()),
                    thumbnail_url,
                    ..SManga::default()
                })
            })
            .collect()
    }

    pub(crate) fn details(&self) -> Result<SManga, SourceError> {
        let title = text(self.first("h1.entry-title")?.ok_or_else(missing_element)?);
        let title = title
            .rsplit_once(" by ")
            .map_or(title.as_str(), |(title, _)| title);
        let article = self
            .first("article.herald-single")?
            .ok_or_else(missing_element)?;
        let thumbnail_url = self
            .first("meta[property='og:image']")?
            .and_then(|el| attribute(el, "content"))
            .map(str::to_owned);
        let author = joined_text(
            self.html
                .select(&selector(".meta-category a[href*='/mangaka/']")?),
        );
        let tags = selector(".meta-tags > a")?;
        let genre = joined_text(
            self.html
                .select(&selector(
                    ".meta-category a:not([href*='/mangaka/']), .meta-tags > a",
                )?)
                .filter(|el| {
                    let href = own_attribute(*el, "href");
                    tags.matches(el)
                        || href
                            .split_once("/yaoi-webtoons/")
                            .is_none_or(|(_, tail)| tail.is_empty())
                }),
        );
        Ok(SManga {
            title: Some(title.to_owned()),
            thumbnail_url,
            author,
            genre,
            description: self.description()?,
            status: status(article),
            ..SManga::default()
        })
    }

    fn description(&self) -> Result<Option<String>, SourceError> {
        let image = selector("img")?;
        let paragraph = selector(".entry-content > p")?;
        let paragraphs = self
            .html
            .select(&paragraph)
            .filter(|el| el.select(&image).next().is_none())
            .filter(|el| !text(*el).to_lowercase().contains("you need to login"));
        let mut sections = Vec::new();
        for paragraph in paragraphs {
            let section = markdown::render(paragraph, &self.base);
            if !section.is_empty()
                && (section != "---" || sections.last().is_some_and(|last| last != "---"))
            {
                sections.push(section);
            }
        }
        if sections.last().is_some_and(|last| last == "---") {
            sections.pop();
        }
        Ok((!sections.is_empty()).then(|| sections.join("\n\n")))
    }

    pub(crate) fn chapters(&self) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters: Vec<_> = self
            .html
            .select(&selector(".mpp-toc a")?)
            .map(|el| chapter(without_domain(&self.abs_url(el, "href")), own_text(el)))
            .collect();
        if chapters.is_empty() {
            chapters.push(chapter(
                self.location.path().to_owned(),
                "Chapter".to_owned(),
            ));
        }
        chapters.reverse();
        if let Some(first) = chapters.first_mut() {
            first.date_upload = self
                .first("meta[property='article:published_time']")?
                .and_then(|el| el.attr("content"))
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis());
        }
        Ok(chapters)
    }

    pub(crate) fn pages(&self) -> Result<Vec<Page>, SourceError> {
        Ok(self
            .html
            .select(&selector(".entry-content img")?)
            .enumerate()
            .map(|(index, el)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(self.abs_url(el, "src")),
                music_key: None,
            })
            .collect())
    }
}

fn chapter(url: String, name: String) -> SChapter {
    SChapter {
        url,
        name,
        chapter_number: -1.0,
        ..SChapter::default()
    }
}

fn status(article: ElementRef<'_>) -> i32 {
    let classes = article.value().classes().collect::<Vec<_>>();
    if classes.contains(&"category-ongoing") {
        1
    } else if [
        "category-completed",
        "tag-completed-yaoi-manga",
        "tag-completed-yaoi-manhwa",
    ]
    .iter()
    .any(|class| classes.contains(class))
    {
        2
    } else if classes.contains(&"category-hiatus") {
        6
    } else {
        0
    }
}

pub(crate) fn manga_slug(url: &Url) -> Option<String> {
    if url.host_str()? != HOST {
        return None;
    }
    let mut segments = url
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .map(|segment| percent_decode_str(segment).decode_utf8_lossy());
    let slug = segments.next()?;
    if let Some(chapter) = segments.next()
        && (chapter.parse::<i32>().is_err() || segments.next().is_some())
    {
        return None;
    }
    Some(slug.into_owned())
}

pub(crate) fn resolve(base: &Url, value: &str) -> String {
    if let Ok(url) = Url::parse(value) {
        if matches!(url.scheme(), "http" | "https" | "ftp") {
            return value.to_owned();
        }
        return String::new();
    }
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

fn without_domain(url: &str) -> String {
    let normalized = url.replace(' ', "%20");
    if let Ok(url) = Url::parse(&normalized) {
        return percent_decode_str(&url[url::Position::BeforePath..])
            .decode_utf8_lossy()
            .into_owned();
    }
    url.to_owned()
}

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(other)
}

pub(crate) fn other(message: impl std::fmt::Display) -> SourceError {
    SourceError::Other(message.to_string())
}

fn missing_element() -> SourceError {
    other("java.lang.NullPointerException: null")
}

pub(crate) fn own_attribute<'a>(el: ElementRef<'a>, name: &str) -> &'a str {
    el.attr(name).unwrap_or_default()
}

fn attribute<'a>(el: ElementRef<'a>, name: &str) -> Option<&'a str> {
    el.attr(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn joined_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> Option<String> {
    let text = elements.map(text).collect::<Vec<_>>().join(", ");
    (!text.is_empty()).then_some(text)
}

pub(crate) fn normalize(text: &str) -> String {
    text.replace(['\u{200b}', '\u{ad}'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    normalize(&raw)
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(value) => Some(value.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_chapter_links_and_preserves_absolute_image_text() {
        let url = Url::parse("https://yaoimangaonline.com/a%20b/12/").unwrap();
        assert_eq!(manga_slug(&url).as_deref(), Some("a b"));
        assert_eq!(
            resolve(&url, "https://example.org/絵.jpg"),
            "https://example.org/絵.jpg"
        );
        assert_eq!(
            resolve(&url, "../image.jpg"),
            "https://yaoimangaonline.com/a%20b/image.jpg"
        );
        assert_eq!(
            without_domain("https://example.org/a b?q=v#f"),
            "/a b?q=v#f"
        );
    }
}
