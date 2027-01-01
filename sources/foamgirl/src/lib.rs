#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://foamgirl.net";
const NAME: &str = "FoamGirl";
const SOURCE_ID: i64 = 5_874_068_195_320_206_396;
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

pub struct FoamGirl {
    info: SourceInfo,
    net: Net,
}

impl FoamGirl {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn percent_decode(value: &str) -> String {
    percent_decode_str(value).decode_utf8_lossy().into_owned()
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn search_url(query: &str, page: i32) -> String {
    let mut url = format!("{BASE_URL}/page/{page}");
    url.push_str("?post_type=post&s=");
    url.push_str(&percent_encode_query(query));
    url
}

fn percent_encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b' ' => out.push('+'),
            b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'%' | 0x00..=0x1F | 0x7F..=0xFF => {
                out.push('%');
                let _formatted = write!(out, "{byte:02X}");
            }
            _ => out.push(char::from(*byte)),
        }
    }
    out
}

fn has_page_pair(url: &str) -> bool {
    url.as_bytes()
        .windows(3)
        .any(|window| matches!(window, [a,b'_',b] if a.is_ascii_digit() && b.is_ascii_digit()))
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%Y.%m.%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |local| local.with_timezone(&Utc).timestamp_millis())
}

fn parse_manga_list(document: &Html) -> Result<MangasPage, SourceError> {
    let item_selector = selector(".update_area .i_list")?;
    let image_selector = selector("img")?;
    let title_selector = selector("a.meta-title")?;
    let link_selector = selector("a")?;
    let next_selector = selector("a.next")?;
    let mut mangas = Vec::new();
    for item in document.select(&item_selector) {
        let thumbnail_url = item
            .select(&image_selector)
            .next()
            .and_then(|image| image.attr("data-original"))
            .map(str::to_owned);
        let title = elements_text(item.select(&title_selector));
        let href = item
            .select(&link_selector)
            .find_map(|link| link.attr("href"));
        mangas.push(SManga {
            url: strip_domain(href.map_or("", str::trim)),
            title: Some(title),
            thumbnail_url,
            initialized: true,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_selector).next().is_some(),
    })
}

#[async_trait]
impl Source for FoamGirl {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, _) = self.get_doc(&format!("{BASE_URL}/page/{page}")).await?;
        parse_manga_list(&document)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (document, _) = self.get_doc(&search_url(query, page)).await?;
        parse_manga_list(&document)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: SManga {
                    initialized: true,
                    ..manga
                },
                chapters,
                related: None,
            });
        }
        let (document, _) = self.get_doc(&Self::manga_url(&manga)).await?;
        let canonical = document
            .select(&selector("link[rel=canonical]")?)
            .find_map(|link| link.attr("href"));
        let date_text: String = elements_text(document.select(&selector("span.image-info-time")?))
            .chars()
            .skip(1)
            .collect();
        let chapter = SChapter {
            url: strip_domain(canonical.map_or("", str::trim)),
            name: "GALLERY".to_owned(),
            chapter_number: 0.0,
            date_upload: parse_date(&date_text),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..manga
            },
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut pages: Vec<Page> = Vec::new();
        let mut page_index: i32 = 0;
        let mut url = Self::chapter_url(chapter);
        loop {
            let (document, base) = self.get_doc(&url).await?;
            for link in document.select(&selector(".imageclick-imgbox")?) {
                pages.push(Page {
                    index: page_index,
                    url: String::new(),
                    image_url: Some(abs_url(&base, link, "href")),
                    music_key: None,
                });
                page_index = page_index.saturating_add(1);
            }
            let Some(next) = document
                .select(&selector(".page-numbers[title=\"Next page\"]")?)
                .next()
                .map(|link| abs_url(&base, link, "href"))
                .filter(|next| has_page_pair(next))
            else {
                break;
            };
            url = next;
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn builds_search_urls() {
        assert_eq!(
            search_url("love", 1),
            "https://foamgirl.net/page/1?post_type=post&s=love"
        );
        assert_eq!(
            search_url("a b&c", 2),
            "https://foamgirl.net/page/2?post_type=post&s=a+b%26c"
        );
    }

    #[test]
    fn finds_page_pairs_in_urls() {
        assert!(has_page_pair("https://foamgirl.net/1840124_2.html"));
        assert!(!has_page_pair("https://foamgirl.net/1840123.html"));
        assert!(!has_page_pair("https://foamgirl.net/1840124_.html"));
    }

    #[test]
    fn parses_dates_at_the_recording_zone() {
        assert_eq!(parse_date("2026.12.6"), 1_796_490_000_000);
        assert_eq!(parse_date("nope"), 0);
    }
}
