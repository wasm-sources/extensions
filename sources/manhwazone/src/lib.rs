#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod livewire;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{CaseSensitivity, ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{SORTS, STATUSES, checked_genres, filter_list, select_state};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwazone.com";
const SOURCE_ID: i64 = 618_830_122_769_950_563;
const AUTHOR_REGEX: &str = r#""author":\s*\[\s*\{"@type":"Person","name":"([^"]+)""#;

pub struct ManhwaZone {
    info: SourceInfo,
    net: Net,
}

impl ManhwaZone {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ManhwaZone".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ManhwaZone ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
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

    fn browse_url(sort: &str, page: i32) -> String {
        format!("{BASE_URL}/series?sortBy={sort}&page={page}")
    }

    async fn fetch_chapters(
        &self,
        snapshot: &str,
        token: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let body = livewire::LivewireRequest::boot_load(token, snapshot)?;
        let request = Request::post(format!("{BASE_URL}/livewire/update"), body.into_bytes())
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?;
        if !(200..300).contains(&response.code) {
            return Ok(Vec::new());
        }
        Ok(livewire::parse_chapters(&response.text()))
    }

    async fn fetch_manga_update(
        &self,
        manga: &SManga,
        chapters: &[SChapter],
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (updated, wire) = {
            let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
            let mut updated = parse_manga_details(&doc, &base)?;
            updated.url.clone_from(&manga.url);
            let wire = wire_snapshot(&doc)?;
            (updated, wire)
        };
        let chapters = if fetch_chapters {
            match wire {
                Some((snapshot, token)) => self.fetch_chapters(&snapshot, &token).await?,
                None => Vec::new(),
            }
        } else {
            chapters.to_vec()
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).ok().map(Into::into),
        _ => None,
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
    let mut params = vec![("page", page.to_string())];
    if !query.trim().is_empty() {
        params.push(("keyword", query.to_owned()));
    }
    let sort = select_state(filters, filters::SORT_POSITION, &SORTS);
    params.push(("sortBy", SORTS.get(sort).unwrap_or(&SORTS[0]).1.to_owned()));
    let status = select_state(filters, filters::STATUS_POSITION, &STATUSES);
    if !STATUSES.get(status).unwrap_or(&STATUSES[0]).1.is_empty() {
        params.push((
            "status",
            STATUSES.get(status).unwrap_or(&STATUSES[0]).1.to_owned(),
        ));
    }
    let genres = checked_genres(filters);
    if !genres.is_empty() {
        params.push(("genres", genres.join("_")));
    }
    let query: Vec<String> = params
        .into_iter()
        .map(|(key, value)| format!("{key}={}", encode_query(&value)))
        .collect();
    format!("{BASE_URL}/series?{}", query.join("&"))
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let article_sel = selector("article.group")?;
    let title_sel = selector(".min-w-0 > a.font-semibold")?;
    let link_sel = selector("a")?;
    let image_sel = selector("img")?;
    let mut mangas = Vec::new();
    for article in doc.select(&article_sel) {
        let title = article
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing entry title".to_owned()))?;
        let link = article
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing entry link".to_owned()))?;
        mangas.push(SManga {
            title: Some(jsoup_text(title)),
            url: abs_url(base, link, "href").map_or_else(String::new, |url| strip_domain(&url)),
            thumbnail_url: article
                .select(&image_sel)
                .next()
                .and_then(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    let next_sel = selector("a[rel=next]")?;
    let nav_sel = selector("nav a")?;
    let has_next_page = doc.select(&next_sel).next().is_some()
        || doc
            .select(&nav_sel)
            .any(|link| jsoup_text(link).contains('›'))
        || mangas.len() >= 24;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn wire_snapshot(doc: &Html) -> Result<Option<(String, String)>, SourceError> {
    let Some(snapshot) = doc
        .select(&selector("div")?)
        .find(|div| {
            div.attr("wire:snapshot").is_some()
                && div.attr("wire:id").is_some()
                && div.attr("wire:init") == Some("bootLoad")
        })
        .and_then(|div| div.attr("wire:snapshot"))
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    let token = doc
        .select(&selector("meta[name=csrf-token]")?)
        .next()
        .and_then(|meta| meta.attr("content"))
        .unwrap_or_default()
        .to_owned();
    Ok(Some((snapshot, token)))
}

fn status_span(element: ElementRef<'_>) -> bool {
    if element
        .value()
        .has_class("badge-sm", CaseSensitivity::CaseSensitive)
    {
        return true;
    }
    let text = jsoup_text(element).to_lowercase();
    text.contains("on going") || text.contains("completed")
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.page-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let description = doc
        .select(&selector("p.page-subtitle")?)
        .next()
        .map(jsoup_text);
    let thumbnail_url = doc
        .select(&selector(r"img.aspect-\[7\/10\], figure.relative img")?)
        .next()
        .and_then(|image| abs_url(base, image, "src"));
    let genre = doc
        .select(&selector("a.badge-genre")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let status_text = doc
        .select(&selector("span")?)
        .find(|span| status_span(*span))
        .map(jsoup_text);
    let lowered = status_text.map(|text| text.to_lowercase());
    let status = match lowered.as_deref() {
        Some("on going" | "ongoing" | "currently publishing") => 1,
        Some("completed" | "finished") => 2,
        Some("on hiatus") => 3,
        Some("discontinued" | "cancelled") => 4,
        _ => 0,
    };
    let author = doc
        .select(&selector(r#"script[type="application/ld+json"]"#)?)
        .next()
        .map(|script| script.text().collect::<String>())
        .and_then(|json| {
            Regex::new(AUTHOR_REGEX)
                .ok()?
                .captures(&json)?
                .get(1)
                .map(|capture| capture.as_str().to_owned())
        })
        .filter(|author| !author.eq_ignore_ascii_case("unknown"));
    Ok(SManga {
        title: Some(jsoup_text(title)),
        description,
        thumbnail_url,
        genre: Some(genre),
        status,
        author,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for ManhwaZone {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        let (doc, base) = self.get_doc(Self::browse_url("popularity", page)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(Self::browse_url("latest", page)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(search_url(page, query, filters)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(&manga, &chapters, fetch_chapters)
            .await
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
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(doc
            .select(&selector("img.lazy-image[data-src]")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: abs_url(&base, image, "data-src"),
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
    fn search_urls_keep_the_original_parameter_order() {
        assert_eq!(
            search_url(1, "love", &[]),
            "https://manhwazone.com/series?page=1&keyword=love&sortBy=popularity"
        );
        assert_eq!(
            search_url(2, "", &[]),
            "https://manhwazone.com/series?page=2&sortBy=popularity"
        );
    }

    #[test]
    fn select_filters_change_the_sort_parameter() {
        let filters = vec![FilterChange {
            position: filters::SORT_POSITION,
            select_state: Some(5),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_url(1, "", &filters),
            "https://manhwazone.com/series?page=1&sortBy=name_asc"
        );
    }

    #[test]
    fn browse_urls_carry_the_sort_and_page() {
        assert_eq!(
            ManhwaZone::browse_url("latest", 3),
            "https://manhwazone.com/series?sortBy=latest&page=3"
        );
    }
}
