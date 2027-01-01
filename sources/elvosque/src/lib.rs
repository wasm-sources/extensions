#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Europe::Madrid;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://elvosque.es";
const SOURCE_ID: i64 = 6_840_774_852_905_014_341;
const TITLE: &str = "El Vosque";
const SERIES_LINK_MAGIC: &str = "/archive/";

static COVERS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("[id^=portadaserie]").ok());
static CHAPTER_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#content_div2 p > a[href*=\"/comic/\"]").ok());
static PAGE_IMAGES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".img_holder img").ok());

pub struct ElVosque {
    info: SourceInfo,
    net: Net,
}

impl ElVosque {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: TITLE.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{TITLE} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn series(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_document(format!("{BASE_URL}/archive/")).await?;
        let covers = COVERS
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid selector [id^=portadaserie]".to_owned()))?;
        let mut series = Vec::new();
        for cover in doc.select(covers) {
            let id = cover
                .attr("id")
                .unwrap_or_default()
                .trim_start_matches("portadaserie")
                .to_owned();
            let about_selector = Selector::parse(&format!("#contenido_serie{id}"))
                .map_err(|error| SourceError::Other(format!("invalid series id {id}: {error}")))?;
            let about = doc.select(&about_selector).next().ok_or_else(|| {
                SourceError::Other(format!("missing description for series {id}"))
            })?;
            let link_selector = Selector::parse(&format!("a[href*=\"{SERIES_LINK_MAGIC}\"]"))
                .map_err(|error| {
                    SourceError::Other(format!("invalid series link selector: {error}"))
                })?;
            let url = about
                .select(&link_selector)
                .next()
                .map_or_else(String::new, |link| {
                    strip_domain(&abs_url(&base, link, "href"))
                });
            let title = cover
                .select(&selector("p")?)
                .next()
                .map_or_else(String::new, jsoup_text);
            let thumbnail_url = cover
                .select(&selector("img")?)
                .next()
                .map(|image| abs_url(&base, image, "src"));
            let description = series_description(about, &base);
            series.push(SManga {
                url,
                title: Some(title),
                thumbnail_url,
                author: Some("Morán".to_owned()),
                artist: Some("Laurielle".to_owned()),
                description,
                ..SManga::default()
            });
        }
        Ok(series)
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        let links = CHAPTER_LINKS
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid chapter link selector".to_owned()))?;
        let date_selector = selector("i")?;
        let mut chapters: Vec<SChapter> = doc
            .select(links)
            .enumerate()
            .map(|(index, link)| {
                let name = own_text(link)
                    .strip_prefix('-')
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let date_upload = link
                    .select(&date_selector)
                    .next()
                    .map_or(0, |date| parse_date(&jsoup_text(date)));
                SChapter {
                    url: strip_domain(&abs_url(&base, link, "href")),
                    name,
                    chapter_number: position_number(index),
                    scanlator: None,
                    date_upload,
                    memo: serde_json::Map::new(),
                    ..Default::default()
                }
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn series_description(about: ElementRef<'_>, base: &Url) -> Option<String> {
    let sections: Vec<String> = about
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "p")
        .map(|paragraph| element_to_markdown(paragraph, base))
        .filter(|section| !section.trim().is_empty())
        .collect();
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn position_number(index: usize) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32"
    )]
    let number = (index + 1) as f32;
    number
}

fn parse_date(value: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Madrid
        .from_local_datetime(&midnight)
        .single()
        .map_or(0, |local| local.timestamp_millis())
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
            value.to_owned()
        }
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    raw_url.find("://").map_or_else(
        || raw_url.to_owned(),
        |index| {
            let rest = &raw_url[index + 3..];
            rest.find('/')
                .map_or_else(|| "/".to_owned(), |slash| rest[slash..].to_owned())
        },
    )
}

#[async_trait]
impl Source for ElVosque {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.series().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.trim().to_lowercase();
        let mangas = self
            .series()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            self.series()
                .await?
                .into_iter()
                .find(|series| series.url == manga.url)
                .ok_or_else(|| {
                    SourceError::Other(
                        "java.util.NoSuchElementException: Collection contains no element matching the predicate."
                            .to_owned(),
                    )
                })?
        } else {
            manga
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            self.chapter_list(&details).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let images = PAGE_IMAGES
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid selector .img_holder img".to_owned()))?;
        Ok(doc
            .select(images)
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
        page.image_url.clone().ok_or(SourceError::Unsupported)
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
    fn dates_are_the_start_of_the_day_in_madrid() {
        assert_eq!(parse_date("2009-04-10"), 1_239_314_400_000);
        assert_eq!(parse_date("2016-01-17"), 1_452_985_200_000);
        assert_eq!(parse_date("10/04/2009"), 0);
    }

    #[test]
    fn own_text_ignores_child_elements_and_normalises_space() {
        let fragment = Html::parse_fragment(
            "<a href=\"/comic/x\"><i>2009-04-10</i> - El asesino de Árboles </a>",
        );
        let link = fragment
            .root_element()
            .first_child()
            .and_then(ElementRef::wrap)
            .expect("link");
        assert_eq!(own_text(link), "- El asesino de Árboles");
    }

    #[test]
    fn chapter_numbers_count_from_the_top_of_the_page() {
        assert_eq!(position_number(0), 1.0);
        assert_eq!(position_number(381), 382.0);
    }

    #[test]
    fn stripping_the_domain_keeps_the_raw_path() {
        assert_eq!(
            strip_domain("https://elvosque.es/comic/vosque/3/el-asesino-de-Árboles"),
            "/comic/vosque/3/el-asesino-de-Árboles"
        );
        assert_eq!(
            strip_domain("http://elvosque.es/archive/vosque/"),
            "/archive/vosque/"
        );
        assert_eq!(strip_domain("/already/relative"), "/already/relative");
    }
}
