#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://megatokyo.com";
const SOURCE_ID: i64 = 2_609_498_548_705_590_664;
const ARCHIVE_PATH: &str = "/archive.php?list_by=date";
const THUMBNAIL_URL: &str = "https://i.ibb.co/yWQM1gY/megatokyo.png";
const AUTHOR: &str = "Fred Gallagher";
const DESCRIPTION: &str = "Relax, we understand j00";
const DATE_PATTERN: &str = "%B %-d, %Y";

static ORDINAL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([0-9]+)(st|nd|rd|th)").ok());
static CONTENT_H2: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.content h2").ok());
static CHAPTER_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("ul li a[name]").ok());
static STRIP_IMG: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("#strip img").ok());

pub struct Megatokyo {
    info: SourceInfo,
    net: Net,
}

fn create_manga() -> SManga {
    SManga {
        url: ARCHIVE_PATH.to_owned(),
        title: Some("Megatokyo".to_owned()),
        artist: Some(AUTHOR.to_owned()),
        author: Some(AUTHOR.to_owned()),
        status: 1,
        description: Some(DESCRIPTION.to_owned()),
        thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
        ..SManga::default()
    }
}

impl Megatokyo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Megatokyo".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Megatokyo ({})", lang.to_uppercase()),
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
}

fn selector(
    selector: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<&'static Selector, SourceError> {
    selector
        .as_ref()
        .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn chapter_list_block(doc: &Html) -> Result<Option<ElementRef<'_>>, SourceError> {
    let heading_sel = selector(&CONTENT_H2, "div.content h2")?;
    let heading = doc.select(heading_sel).find(|heading| {
        jsoup_text(*heading)
            .to_lowercase()
            .contains("comics by date")
    });
    Ok(heading.and_then(|heading| {
        heading
            .next_siblings()
            .find_map(ElementRef::wrap)
            .filter(|sibling| sibling.value().name() == "div")
    }))
}

fn strip_ordinal(raw: &str) -> String {
    match ORDINAL_RE.as_ref() {
        Some(re) => re.replace_all(raw, "$1").into_owned(),
        None => raw.to_owned(),
    }
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(&strip_ordinal(raw), DATE_PATTERN) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector(&CHAPTER_LINKS, "ul li a[name]")?;
    let Some(block) = chapter_list_block(doc)? else {
        return Ok(Vec::new());
    };
    let mut chapters: Vec<SChapter> = block
        .select(link_sel)
        .map(|element| {
            let url = element.attr("href").unwrap_or_default().to_owned();
            let number = url
                .rsplit('/')
                .next()
                .and_then(|last| last.parse::<f32>().ok())
                .unwrap_or(-1.0);
            SChapter {
                chapter_number: number,
                name: jsoup_text(element),
                date_upload: parse_date(element.attr("title").unwrap_or_default()),
                url,
                ..SChapter::default()
            }
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for Megatokyo {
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
            mangas: vec![create_manga()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Vec::new(),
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
        let mut updated_manga = if fetch_details {
            create_manga()
        } else {
            manga.clone()
        };
        updated_manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: updated_manga,
                chapters,
                related: None,
            });
        }
        let (doc, _) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: parse_chapters(&doc)?,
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
        let strip_sel = selector(&STRIP_IMG, "#strip img")?;
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        Ok(doc
            .select(strip_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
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
    fn ordinals_are_stripped_before_parsing() {
        assert_eq!(strip_ordinal("January 1st, 2026"), "January 1, 2026");
        assert_eq!(strip_ordinal("May 22nd, 2019"), "May 22, 2019");
        assert_eq!(strip_ordinal("March 3rd, 2001"), "March 3, 2001");
        assert_eq!(strip_ordinal("July 11th, 2004"), "July 11, 2004");
        assert_eq!(strip_ordinal("no date here"), "no date here");
    }

    #[test]
    fn dates_are_midnight_of_the_named_day() {
        let parsed = parse_date("February 6th, 2000");
        assert_eq!(parsed, parse_date("February 6, 2000"));
        assert_ne!(parsed, 0);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn chapter_links_without_a_number_fall_back_to_minus_one() {
        let doc = Html::parse_document(
            r#"<div class="content"><h2>Comics by Date</h2><div><ul>
                <li><a name="x" href="/comic/1234" title="January 1st, 2026">Chapter 1234</a></li>
                <li><a name="y" href="/comic/" title="">Chapter 0</a></li>
            </ul></div></div>"#,
        );
        let chapters = parse_chapters(&doc).expect("chapters");
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/comic/");
        assert_eq!(chapters.first().unwrap().chapter_number, -1.0);
        assert_eq!(chapters.get(1).unwrap().url, "/comic/1234");
        assert_eq!(chapters.get(1).unwrap().chapter_number, 1234.0);
        assert_eq!(chapters.get(1).unwrap().name, "Chapter 1234");
    }

    #[test]
    fn only_the_block_after_the_heading_is_read() {
        let doc = Html::parse_document(
            r#"<div class="content"><h2>Other</h2><div><ul>
                <li><a name="x" href="/comic/1">No</a></li>
            </ul></div></div>"#,
        );
        assert_eq!(parse_chapters(&doc).expect("chapters").len(), 0);
    }
}
