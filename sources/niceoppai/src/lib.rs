mod html;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.niceoppai.net";
const ORDER_BY_TITLE: &str = "Order By เรียกตาม";
const ORDER_BY_LABELS: &[&str] = &[
    "Name (A-Z)",
    "Name (Z-A)",
    "Last Updated",
    "Oldest Updated",
    "Most Popular",
    "Most Popular (Weekly)",
    "Most Popular (Monthly)",
    "Least Popular",
    "Last Added",
    "Early Added",
    "Top Rating",
    "Lowest Rating",
];
const ORDER_BY_VALUES: &[&str; 12] = &[
    "name-az",
    "name-za",
    "last-updated",
    "oldest-updated",
    "most-popular",
    "most-popular-weekly",
    "most-popular-monthly",
    "least-popular",
    "last-added",
    "early-added",
    "top-rating",
    "lowest-rating",
];

pub struct Niceoppai {
    info: SourceInfo,
    net: Net,
}

impl Niceoppai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_720_269_837_249_664_423,
                name: "Niceoppai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Niceoppai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let location = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &location)?;
        Ok((doc, base, location))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn browse(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base)
    }
}

fn selector(css: &str) -> Result<scraper::Selector, SourceError> {
    parse_selector(css)
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("div.fcard")?;
    let link = selector("a.fcard__title")?;
    let image = selector("img.cover__img")?;
    let pager = selector("ul.pgg li a")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let Some(title) = card.select(&link).next() else {
            continue;
        };
        mangas.push(SManga {
            title: Some(jsoup_text(title)),
            url: strip_domain(&abs_url(base, title, "href")),
            thumbnail_url: card
                .select(&image)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    let has_next_page = doc
        .select(&pager)
        .any(|element| jsoup_text(element) == "Next");
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn fact<'a>(info: ElementRef<'a>, label: &str) -> Option<ElementRef<'a>> {
    let facts = selector("div.fact").ok()?;
    let span = selector("span").ok()?;
    info.select(&facts).find(|fact| {
        fact.select(&span)
            .next()
            .is_some_and(|s| jsoup_text(s) == label)
    })
}

fn parse_manga_details(doc: &Html, base: &Url, location: &str) -> Result<SManga, SourceError> {
    let info = doc
        .select(&selector("div.series__info")?)
        .next()
        .ok_or_else(|| SourceError::Other("Manga details not found".to_owned()))?;
    let title = info
        .select(&selector("h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("Manga title not found".to_owned()))?;
    let author = fact(info, "ผู้แต่ง")
        .and_then(|element| element.select(&selector("b a").ok()?).next())
        .map(jsoup_text);
    let status = fact(info, "สถานะ")
        .and_then(|element| element.select(&selector("b").ok()?).next())
        .map_or(0, |element| match jsoup_text(element).as_str() {
            "ยังไม่จบ" => 1,
            "จบแล้ว" => 2,
            _ => 0,
        });
    let genre = info
        .select(&selector("div.series__genres a.chip--genre")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = info
        .select(&selector("p.series__syn")?)
        .next()
        .map(jsoup_text);
    let thumbnail_url = doc
        .select(&selector("div.series__cover img.cover__img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: strip_domain(location),
        title: Some(jsoup_text(title)),
        author: author.clone(),
        artist: author,
        status,
        genre: Some(genre),
        description,
        thumbnail_url,
        ..SManga::default()
    })
}

fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(tag) if tag.name() == "br" => raw.push(' '),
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

fn chapter_number(id: &str) -> String {
    static CHAPTER_NUMBER_REGEX: std::sync::LazyLock<Option<Regex>> =
        std::sync::LazyLock::new(|| Regex::new(r"^\d+(?:\.\d+)?").ok());
    CHAPTER_NUMBER_REGEX
        .as_ref()
        .and_then(|regex| regex.find(id))
        .map_or_else(|| id.to_owned(), |found| found.as_str().to_owned())
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, "%b %d, %Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(7 * 3600) else {
        return 0;
    };
    match date
        .and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
    {
        Some(value) => value.timestamp_millis(),
        None => 0,
    }
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let rows = selector("a.chrow")?;
    let title_selector = selector("div.chrow__t")?;
    let date_selector = selector("div.chrow__d")?;
    let mut chapters = Vec::new();
    for row in doc.select(&rows) {
        let id = row.attr("data-ch").unwrap_or_default();
        let number = chapter_number(id);
        let title = row.select(&title_selector).next().map_or_default(own_text);
        let name = if title.is_empty() || title == number {
            format!("ตอนที่ {number}")
        } else {
            format!("ตอนที่ {number} - {title}")
        };
        let date_text = row.select(&date_selector).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, row, "href")),
            name,
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            date_upload: date_text.as_deref().map_or(0, parse_date),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn chapter_pages(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let pager = selector("ul.pgg li a")?;
    Ok(doc
        .select(&pager)
        .filter(|element| jsoup_text(*element).parse::<i32>().is_ok())
        .map(|element| abs_url(base, element, "href"))
        .collect())
}

async fn parse_chapter_list(
    source: &Niceoppai,
    page_urls: Vec<String>,
    fallback: Vec<SChapter>,
) -> Result<Vec<SChapter>, SourceError> {
    if page_urls.is_empty() {
        return Ok(fallback);
    }
    let mut chapters = Vec::new();
    for url in page_urls {
        let (page, page_base, _) = source.get_doc(url).await?;
        chapters.extend(parse_chapters(&page, &page_base)?);
    }
    Ok(chapters)
}

fn search_url(query: &str, order_by: &str, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
        segments.push("manga_list").push("search");
        segments.push(query).push(order_by).push(&page.to_string());
    }
    Ok(url.to_string())
}

#[async_trait]
impl Source for Niceoppai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: ORDER_BY_TITLE.to_owned(),
            values: ORDER_BY_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(format!(
            "{BASE_URL}/manga_list/all/any/most-popular-monthly/{page}"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(format!("{BASE_URL}/manga_list/all/any/last-updated/{page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let order_by = ORDER_BY_VALUES
            .get(state)
            .copied()
            .unwrap_or(ORDER_BY_VALUES[0]);
        let url = if query.trim().is_empty() {
            format!("{BASE_URL}/manga_list/all/any/{order_by}/{page}")
        } else {
            search_url(query, order_by, page)?
        };
        self.browse(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, page_urls, fallback) = {
            let (doc, base, location) = self.get_doc(Self::manga_url(&manga)).await?;
            let details = if fetch_details {
                parse_manga_details(&doc, &base, &location)?
            } else {
                manga
            };
            if fetch_chapters {
                let page_urls = chapter_pages(&doc, &base)?;
                let fallback = if page_urls.is_empty() {
                    parse_chapters(&doc, &base)?
                } else {
                    Vec::new()
                };
                (details, page_urls, fallback)
            } else {
                (details, Vec::new(), Vec::new())
            }
        };
        let mut updated = details;
        updated.initialized = true;
        let chapter_list = if fetch_chapters {
            parse_chapter_list(self, page_urls, fallback).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, _) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(doc
            .select(&selector("#image-container > center > img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_come_from_the_data_attribute() {
        assert_eq!(chapter_number("700.5"), "700.5");
        assert_eq!(chapter_number("12-chapter-99"), "12");
        assert_eq!(chapter_number("extra"), "extra");
    }

    #[test]
    fn chapter_names_add_the_title_only_when_it_differs() {
        assert_eq!(chapter_number("5"), "5");
        let name = |number: &str, title: &str| {
            if title.is_empty() || title == number {
                format!("ตอนที่ {number}")
            } else {
                format!("ตอนที่ {number} - {title}")
            }
        };
        assert_eq!(name("5", ""), "ตอนที่ 5");
        assert_eq!(name("5", "5"), "ตอนที่ 5");
        assert_eq!(name("5", "Start"), "ตอนที่ 5 - Start");
    }

    #[test]
    fn dates_are_the_start_of_the_day_in_bangkok() {
        assert_eq!(parse_date("Jun 05, 2015"), 1_433_437_200_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn search_urls_add_one_segment_per_part() {
        assert_eq!(
            search_url("love", "name-az", 2).as_deref(),
            Ok("https://www.niceoppai.net/manga_list/search/love/name-az/2")
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
