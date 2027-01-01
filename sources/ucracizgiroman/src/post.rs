use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Europe::Istanbul;
use ext_common::Response;
use ext_common::api::{ExtraInfo, Page, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::{Position, Url};

use crate::feed::cover_url;
use crate::markdown::escape_markdown;
use crate::{invalid_url, missing_element};

pub(crate) const DRIVE_FRAME: &str = "iframe[src*='drive.google.com/file/d/']";
static LINE_BREAK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"<br[ \t\r\n\x0b\x0c]*/?>").ok());
static FIELD: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([A-ZÇĞİÖŞÜ ]+):[ \t\r\n\x0b\x0c]*(.+)$").ok());

pub(crate) struct Post {
    pub doc: Html,
    pub location: Url,
    pub base: Url,
}

impl Post {
    pub(crate) fn parse(response: &Response) -> Result<Self, SourceError> {
        let doc = Html::parse_document(&response.text());
        let location = Url::parse(&response.url).map_err(invalid_url)?;
        let base = doc
            .select(&selector("base[href]")?)
            .find_map(|element| resolve_attr(&location, element, "href"))
            .unwrap_or_else(|| location.clone());
        Ok(Self {
            doc,
            location,
            base,
        })
    }

    pub(crate) fn first(&self, css: &str) -> Result<Option<ElementRef<'_>>, SourceError> {
        Ok(self.doc.select(&selector(css)?).next())
    }

    pub(crate) fn named_link(&self, css: &str, label: &str) -> Result<Option<Url>, SourceError> {
        Ok(self
            .doc
            .select(&selector(css)?)
            .find(|element| same_label(element_text(*element).as_str(), label))
            .and_then(|element| resolve_attr(&self.base, element, "href")))
    }

    pub(crate) fn manga(&self, url: &str) -> Result<SManga, SourceError> {
        let mut fields = HashMap::new();
        let mut summary = Vec::new();
        if let Some(description) = self.first("p#description")? {
            let html = description.inner_html();
            for line in LINE_BREAK
                .as_ref()
                .into_iter()
                .flat_map(|pattern| pattern.split(&html))
            {
                let text = element_text(Html::parse_fragment(line).root_element());
                if let Some(captures) = FIELD.as_ref().and_then(|pattern| pattern.captures(&text))
                    && let Some((name, value)) = captures.get(1).zip(captures.get(2))
                {
                    fields.insert(name.as_str().to_owned(), value.as_str().to_owned());
                } else {
                    summary.push(text);
                }
            }
        }
        let status = match fields
            .get("DURUM")
            .map(|status| turkish_lowercase(status))
            .as_deref()
        {
            Some("devam ediyor") => 1,
            Some("tamamlandı") => 2,
            Some("teliflendi") => 3,
            _ => 0,
        };
        let update_strategy = if status == 2 || self.first("div.issue")?.is_none() {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        };
        let thumbnail_url = self.first("img#cover")?.map(|cover| {
            resolve_attr(&self.base, cover, "src")
                .map_or_else(String::new, |url| cover_url(url.as_str()))
        });
        let alt_titles = fields
            .get("ORİJİNAL İSİM")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map_or_default(|value| vec![value.to_owned()]);
        let extra_info = [
            ("ANA SERİ", "Ana seri"),
            ("YAYINEVİ", "Yayınevi"),
            ("YAYIN YILI", "Yayın yılı"),
            ("SERİ", "Seri"),
        ]
        .into_iter()
        .filter_map(|(key, label)| {
            fields
                .get(key)
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .map(|value| ExtraInfo {
                    label: label.to_owned(),
                    value: value.to_owned(),
                })
        })
        .collect();
        Ok(SManga {
            url: url.to_owned(),
            title: Some(self.title()?),
            alt_titles,
            thumbnail_url,
            description: summary_description(&summary),
            extra_info,
            status,
            update_strategy,
            initialized: true,
            ..SManga::default()
        })
    }

    fn title(&self) -> Result<String, SourceError> {
        self.first("h1.post_title")?
            .map(element_text)
            .ok_or_else(missing_element)
    }

    pub(crate) fn chapters(&self, url: &str) -> Result<Vec<SChapter>, SourceError> {
        if self.first("div.issue")?.is_none() {
            return if self.is_readable()? {
                Ok(vec![chapter(url.to_owned(), self.title()?, -1.0)])
            } else {
                Ok(Vec::new())
            };
        }
        let mut chapters = Vec::new();
        let mut seen = HashSet::new();
        let links = selector("a[href]")?;
        let title = selector(".uk-accordion-title")?;
        for issue in self.doc.select(&selector("div.issue li")?) {
            let Some(link) = issue
                .select(&links)
                .find(|element| same_label(&element_text(*element), "Online Oku"))
            else {
                continue;
            };
            let path = resolve_attr(&self.base, link, "href")
                .map_or_else(String::new, |url| url[Position::BeforePath..].to_owned());
            let name = issue
                .select(&title)
                .next()
                .map(element_text)
                .ok_or_else(missing_element)?;
            if seen.insert(path.clone()) {
                chapters.push(chapter(path, name, issue_number(chapters.len())));
            }
        }
        chapters.reverse();
        Ok(chapters)
    }

    pub(crate) fn is_readable(&self) -> Result<bool, SourceError> {
        Ok(self.first(DRIVE_FRAME)?.is_some() || self.images()?.next().is_some())
    }

    pub(crate) fn image_pages(&self) -> Result<Vec<Page>, SourceError> {
        Ok(self
            .images()?
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    resolve_attr(&self.base, image, "src").map_or_else(String::new, Into::into),
                ),
                music_key: None,
            })
            .collect())
    }

    fn images(&self) -> Result<impl Iterator<Item = ElementRef<'_>>, SourceError> {
        let images = selector("div.post_body div.separator img")?;
        let links = selector("a[href]")?;
        Ok(self
            .doc
            .root_element()
            .descendent_elements()
            .filter(move |element| {
                images.matches(element)
                    && !element
                        .ancestors()
                        .filter_map(ElementRef::wrap)
                        .any(|ancestor| links.matches(&ancestor))
            }))
    }
}

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn resolve_attr(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<Url> {
    let value = element.attr(attribute)?.trim();
    (!value.is_empty()).then(|| base.join(value).ok()).flatten()
}

pub(crate) fn element_text(element: ElementRef<'_>) -> String {
    let mut text = String::new();
    append_text(element, &mut text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(value) => text.push_str(value),
            Node::Element(value) if matches!(value.name(), "script" | "style") => {}
            Node::Element(value) => {
                let block = matches!(
                    value.name(),
                    "br" | "div"
                        | "p"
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
                        | "section"
                );
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn same_label(text: &str, label: &str) -> bool {
    let fold = |character: char| match character {
        'İ' | 'ı' => 'i',
        character => character.to_lowercase().next().unwrap_or(character),
    };
    text.chars().map(fold).eq(label.chars().map(fold))
}

fn turkish_lowercase(text: &str) -> String {
    text.replace("I\u{307}", "i")
        .replace('I', "ı")
        .replace('İ', "i")
        .to_lowercase()
}

fn summary_description(summary: &[String]) -> Option<String> {
    let text = summary.join("\n");
    let escaped = escape_markdown(text.trim());
    (!escaped.is_empty()).then_some(escaped)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "the source API stores issue numbers as f32"
)]
fn issue_number(index: usize) -> f32 {
    index as f32 + 1.0
}

fn chapter(url: String, name: String, chapter_number: f32) -> SChapter {
    let number = (chapter_number >= 0.0).then(|| chapter_number_string(f64::from(chapter_number)));
    SChapter {
        date_upload: post_date(&url),
        url,
        name,
        chapter_number,
        number,
        ..SChapter::default()
    }
}

fn post_date(url: &str) -> i64 {
    let prefix = url.strip_prefix('/').unwrap_or(url);
    let Some((year, month)) = prefix.get(..7).and_then(|prefix| prefix.split_once('/')) else {
        return 0;
    };
    if year.len() != 4
        || month.len() != 2
        || !year
            .bytes()
            .chain(month.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return 0;
    }
    year.parse::<i32>()
        .ok()
        .zip(month.parse::<u32>().ok())
        .filter(|(year, _)| *year != 0)
        .and_then(|(year, month)| NaiveDate::from_ymd_opt(year, month, 1))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Istanbul.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_use_the_first_day_of_the_post_month_in_istanbul() {
        assert_eq!(post_date("/2020/01/tale.html"), 1_577_826_000_000);
        assert_eq!(post_date("/2020/13/tale.html"), 0);
    }

    #[test]
    fn text_preserves_inline_adjacency_and_separates_blocks() {
        let doc = Html::parse_fragment("<p>A<strong>B</strong></p><p>C<br> D</p>");
        assert_eq!(element_text(doc.root_element()), "AB C D");
    }

    #[test]
    fn reader_images_exclude_linked_covers_and_resolve_relative_paths() {
        let response = Response {
            code: 200,
            url: "https://example.test/posts/comic.html".to_owned(),
            headers: Vec::new(),
            body: br#"<div class="post_body"><div class="separator">
                <a href="cover.jpg"><img src="thumb.jpg"></a>
                <img src="pages/1.jpg"><img src="/pages/2.jpg">
                </div></div>"#
                .to_vec(),
        };
        let post = Post::parse(&response).unwrap();
        let pages = post.image_pages().unwrap();
        assert!(post.is_readable().unwrap());
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://example.test/posts/pages/1.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://example.test/pages/2.jpg")
        );
    }
}
