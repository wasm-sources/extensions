#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://loadingartist.com";
const SOURCE_ID: i64 = 1_555_415_289_901_855_998;
const SEARCH_JSON: &str = "https://loadingartist.com/search.json";
const THUMBNAIL_URL: &str = "https://loadingartist.com/img/bg/logo-text_dark.png";
const MANGA_URL: &str = "/archives";
const VALID_SECTIONS: &[&str] = &["comic", "game", "art"];

#[derive(Deserialize)]
struct Comic {
    url: String,
    title: String,
    #[serde(default)]
    date: String,
    section: String,
}

pub struct LoadingArtist {
    info: SourceInfo,
    net: Net,
}

impl LoadingArtist {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Loading Artist".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Loading Artist ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: MANGA_URL.to_owned(),
            title: Some("Loading Artist".to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            artist: Some("Loading Artist".to_owned()),
            author: Some("Loading Artist".to_owned()),
            description: None,
            genre: None,
            status: 1,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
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

#[async_trait]
impl Source for LoadingArtist {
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
            mangas: vec![Self::create_manga()],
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
        Err(SourceError::Other(
            "Search not available for this source".to_owned(),
        ))
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let response = self
            .net
            .send(Request::get(SEARCH_JSON).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let comics: Vec<Comic> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("search.json: {error}")))?;
        let chapters = comics
            .into_iter()
            .filter(|comic| VALID_SECTIONS.contains(&comic.section.as_str()))
            .map(|comic| SChapter {
                url: strip_domain(&comic.url),
                name: comic.title,
                chapter_number: -1.0,
                scanlator: None,
                date_upload: parse_date(&comic.date),
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| absolute(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = absolute(&chapter.url);
        let (doc, base) = self.get_doc(&url).await?;
        let selector = selector("div.main-image-container img")?;
        let image = doc
            .select(&selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing comic image".to_owned()))?;
        Ok(vec![Page {
            index: 0,
            url,
            image_url: Some(abs_url(&base, image, "src")),
            music_key: None,
        }])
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

fn absolute(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: scraper::ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_date_resolves_local_midnight() {
        let midnight = NaiveDate::parse_from_str("2026-03-24", "%Y-%m-%d")
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        assert_eq!(
            parse_date("2026-03-24"),
            Local
                .from_local_datetime(&midnight)
                .earliest()
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("24/03/2026"), 0);
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://loadingartist.com/comic/be-write-back/"),
            "/comic/be-write-back/"
        );
        assert_eq!(strip_domain("/comic/bookworm/"), "/comic/bookworm/");
    }

    #[test]
    fn absolute_prefixes_the_base_url() {
        assert_eq!(
            absolute("/comic/bookworm/"),
            "https://loadingartist.com/comic/bookworm/"
        );
    }
}
