mod date;
mod filters;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_date;
use crate::filters::CATEGORIES;
use crate::html::{
    abs_url, document_base, elements_text, jsoup_text, parse_selector, strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://misskon.com";

static FULL_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/(\d{4}/\d{2}/\d{2})/").ok());
static YEAR_MONTH_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/(\d{4}/\d{2})/").ok());

pub struct MissKon {
    info: SourceInfo,
    net: Net,
}

impl MissKon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 492_049_561_920_540_214,
                name: "MissKon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MissKon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn post_list(&self, url: &str) -> Result<Vec<SManga>, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let selector = parse_selector("article.item-list")?;
        document
            .select(&selector)
            .map(|element| manga_from_element(element, &base))
            .collect()
    }

    fn category_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
        let state = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        if let Some((_, path)) = CATEGORIES.get(state)
            && state > 0
        {
            return format!("{BASE_URL}{path}");
        }
        format!("{BASE_URL}/page/{page}/?s={}", encode_query(query))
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

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte >> 4)]));
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte & 0x0f)]));
        }
    }
    out
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title_selector = parse_selector(".post-box-title")?;
    let title_element = element
        .select(&title_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing .post-box-title".to_owned()))?;
    let title = jsoup_text(title_element);
    let thumbnail_selector = parse_selector(".post-thumbnail img")?;
    let thumbnail_url = element
        .select(&thumbnail_selector)
        .next()
        .map(|image| abs_url(base, image, "data-src"));
    let link_selector = parse_selector("a")?;
    let link = title_element
        .select(&link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing title link".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_manga_details(document: &Html) -> Result<SManga, SourceError> {
    let inner_selector = parse_selector("article > .post-inner")?;
    let inner = document
        .select(&inner_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing .post-inner".to_owned()))?;
    let title_selector = parse_selector(".post-title")?;
    let title = elements_text(inner.select(&title_selector));
    let tag_selector = parse_selector(".post-tag > a")?;
    let genre = inner
        .select(&tag_selector)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: Some(genre),
        status: 2,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(document: &Html, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
    let image_selector = parse_selector(".entry img")?;
    let raw_date = document
        .select(&image_selector)
        .next()
        .map(|image| image.attr("data-src").unwrap_or("").to_owned());
    let date_upload = parse_date(upload_date(raw_date.as_deref()).as_deref());
    let link_selector = parse_selector("div.page-link:first-of-type a.post-page-numbers")?;
    let max_page = document
        .select(&link_selector)
        .next_back()
        .map(jsoup_text)
        .and_then(|text| text.parse::<i32>().ok())
        .unwrap_or(1);
    Ok((1..=max_page)
        .rev()
        .map(|page| SChapter {
            url: format!("{manga_url}/{page}"),
            name: format!("Page {page}"),
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        })
        .collect())
}

fn upload_date(raw_url: Option<&str>) -> Option<String> {
    let source = raw_url?;
    if let Some(found) = FULL_DATE_RE
        .as_ref()
        .and_then(|regex| regex.captures(source))
        && let Some(date) = found.get(1)
    {
        return Some(date.as_str().to_owned());
    }
    YEAR_MONTH_RE
        .as_ref()
        .and_then(|regex| regex.captures(source))
        .and_then(|found| found.get(1))
        .map(|date| format!("{}/01", date.as_str()))
}

#[async_trait]
impl Source for MissKon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Unable to further search in the category!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
        ])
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
        let mangas = self.post_list(&format!("{BASE_URL}/top3/")).await?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_document(&format!("{BASE_URL}/page/{page}"))
            .await?;
        let selector = parse_selector("article.item-list")?;
        let mangas = document
            .select(&selector)
            .map(|element| manga_from_element(element, &base))
            .collect::<Result<Vec<_>, _>>()?;
        let next_selector = parse_selector(".current + a.page")?;
        let has_next_page = document.select(&next_selector).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::category_url(page, query, filters);
        let (document, base) = self.get_document(&url).await?;
        let selector = parse_selector("article.item-list")?;
        let mangas = document
            .select(&selector)
            .map(|element| manga_from_element(element, &base))
            .collect::<Result<Vec<_>, _>>()?;
        let next_selector = parse_selector("div.content > div.pagination > span.current + a")?;
        let has_next_page = document.select(&next_selector).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, _) = self
            .get_document(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let details = parse_manga_details(&document)?;
        let chapters = parse_chapters(&document, &manga.url)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self
            .get_document(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let selector = parse_selector("div.post-inner > div.entry > p > img")?;
        Ok(document
            .select(&selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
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
            let _ = sender.send(100).await;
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
    fn builds_the_search_url_without_a_category() {
        assert_eq!(
            MissKon::category_url(2, "love", &[]),
            "https://misskon.com/page/2/?s=love"
        );
    }

    #[test]
    fn picks_the_selected_category() {
        let filters = vec![FilterChange {
            position: 2,
            select_state: Some(5),
            ..FilterChange::default()
        }];
        assert_eq!(
            MissKon::category_url(1, "", &filters),
            "https://misskon.com/tag/mtcos/"
        );
    }

    #[test]
    fn reads_the_upload_date_from_the_image_path() {
        assert_eq!(
            upload_date(Some(
                "https://kul.misskon.com/uploads/2026/11/30/photo-001.webp"
            )),
            Some("2026/11/30".to_owned())
        );
        assert_eq!(
            upload_date(Some(
                "https://kul.misskon.com/uploads/2026/11/photo-001.webp"
            )),
            Some("2026/11/01".to_owned())
        );
        assert_eq!(
            upload_date(Some("https://kul.misskon.com/photo.webp")),
            None
        );
    }
}
