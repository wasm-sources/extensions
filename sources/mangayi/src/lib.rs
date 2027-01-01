#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangayi.com";
const SOURCE_ID: i64 = 712_011_166_912_060_070;
const COVER_BASE: &str = "https://scp.keterfoundation.com/cover";
const INITIAL_PAGE_SIZE: i32 = 24;

pub struct MangaYi {
    info: SourceInfo,
    net: Net,
    page_size: Mutex<i32>,
}

#[derive(Deserialize)]
struct SearchResponse {
    results: Vec<MangaDto>,
    total: i32,
}

#[derive(Deserialize)]
struct MangaDto {
    i: String,
    t: String,
}

impl MangaYi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaYi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("MangaYi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            page_size: Mutex::new(INITIAL_PAGE_SIZE),
        }
    }

    async fn search_page(&self, body: String, page: i32) -> Result<MangasPage, SourceError> {
        let request = Request::post(format!("{BASE_URL}/api/search"), body.into_bytes())
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let parsed: SearchResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let result_count = i32::try_from(parsed.results.len()).unwrap_or(i32::MAX);
        let page_size = {
            let mut size = self
                .page_size
                .lock()
                .map_err(|_error| SourceError::Other("page size lock poisoned".to_owned()))?;
            *size = (*size).max(result_count);
            *size
        };
        let mangas = parsed
            .results
            .into_iter()
            .map(MangaDto::into_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page * page_size < parsed.total,
        })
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

impl MangaDto {
    fn into_smanga(self) -> SManga {
        SManga {
            thumbnail_url: Some(format!("{COVER_BASE}/{}.jpg", self.i)),
            url: self.i,
            title: Some(self.t),
            ..SManga::default()
        }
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

fn abs_attr(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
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

pub fn search_body(page: i32, query: Option<&str>) -> Result<String, SourceError> {
    match query {
        Some(query) => {
            let encoded = serde_json::to_string(query)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            Ok(format!("{{\"p\":{page},\"s\":{encoded}}}"))
        }
        None => Ok(format!("{{\"p\":{page},\"t\":1}}")),
    }
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%d %B %Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .map_or(0, |naive| Utc.from_utc_datetime(&naive).timestamp_millis())
}

fn parse_status(raw: Option<&str>) -> i32 {
    match raw.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus" | "on hiatus") => 6,
        Some("cancelled") => 5,
        _ => 0,
    }
}

fn response_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector("h1.m-title")?;
    let author_sel = selector(".m-authors")?;
    let summary_sel = selector(".m-summary p")?;
    let genre_sel = selector(".m-genres .pill")?;
    let stat_sel = selector(".m-stat")?;
    let value_sel = selector(".value")?;
    let cover_sel = selector(".cover-wrap img.cover-image")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let description = doc
        .select(&summary_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join("\n");
    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    let status = doc
        .select(&stat_sel)
        .find(|stat| jsoup_text(*stat).to_lowercase().contains("status"))
        .and_then(|stat| stat.select(&value_sel).next())
        .map(jsoup_text);
    Ok(SManga {
        title: Some(jsoup_text(title)),
        author: doc.select(&author_sel).next().map(jsoup_text),
        description: Some(description),
        genre: Some(genres.join(", ")),
        status: parse_status(status.as_deref()),
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|cover| abs_attr(base, cover, "src")),
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("div.chapters-list a.c:not(.unreleased)")?;
    let title_sel = selector(".t")?;
    let date_sel = selector(".chapter-d")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let title = link
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date = link.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_attr(base, link, "href")),
            name: jsoup_text(title),
            date_upload: parse_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for MangaYi {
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
        let body = search_body(page, None)?;
        self.search_page(body, page).await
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
        let body = search_body(page, Some(query))?;
        self.search_page(body, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/read/{}/", manga.url)))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        let mut details = parse_details(&doc, &base)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        let image_sel = selector("div.c-images img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_attr(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn serialises_search_bodies_without_null_fields() {
        assert_eq!(search_body(1, None).unwrap(), r#"{"p":1,"t":1}"#);
        assert_eq!(search_body(2, None).unwrap(), r#"{"p":2,"t":1}"#);
        assert_eq!(
            search_body(1, Some("love")).unwrap(),
            r#"{"p":1,"s":"love"}"#
        );
        assert_eq!(
            search_body(3, Some("a \"quote\"")).unwrap(),
            r#"{"p":3,"s":"a \"quote\""}"#
        );
    }

    #[test]
    fn parses_long_dates_in_utc() {
        assert_eq!(parse_date(Some("4 December 2026")), 1_796_342_400_000);
        assert_eq!(parse_date(Some("nope")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn maps_status_text_to_codes() {
        assert_eq!(parse_status(Some("Ongoing")), 1);
        assert_eq!(parse_status(Some("Completed")), 2);
        assert_eq!(parse_status(Some("On Hiatus")), 6);
        assert_eq!(parse_status(Some("Cancelled")), 5);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn makes_cover_urls_from_slugs() {
        let manga = MangaDto {
            i: "gaku".to_owned(),
            t: "Gaku".to_owned(),
        }
        .into_smanga();
        assert_eq!(manga.url, "gaku");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://scp.keterfoundation.com/cover/gaku.jpg")
        );
    }
}
