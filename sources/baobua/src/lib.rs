mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, base_url, select, text};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://baobua.net";
const IMAGE_SELECTOR: &str = "div.contentme a[href^=\"/img.html\"] img";
static DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""datePublished":"([^"]+)""#).ok());
static WP_COM: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^https://i\d+\.wp\.com/").ok());
static WP_COM_REPLACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"https://i\d+\.wp\.com/").ok());

const CATEGORIES: &[(&str, &str)] = &[
    ("", ""),
    ("Ao-yem", "Ao-yem"),
    ("Asia", "Asia"),
    ("Beauty", "beauty"),
    ("Bikini", "Bikini"),
    ("China", "China"),
    ("Cosplay", "Cosplay"),
    ("Japan", "Japan"),
    ("Nude", "Nude"),
    ("Sexy", "Sexy"),
    ("Top", "Top"),
    ("Tattoo", "tattoo"),
    ("Vietnam", "Vietnam"),
];

pub struct BaoBua {
    info: SourceInfo,
    net: Net,
}

impl BaoBua {
    #[must_use]
    pub fn new(_lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 514_187_608_699_312_366,
                name: "BaoBua".to_owned(),
                lang: "all".to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: "BaoBua (ALL)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = base_url(&document, &response.url)?;
        Ok((document, base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn parse_mangas_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        parse_mangas(&document, &base)
    }
}

fn normalize_image_url(url: &str) -> String {
    let matched = WP_COM.as_ref().is_some_and(|re| re.is_match(url));
    if !matched {
        return url.to_owned();
    }
    let replaced = WP_COM_REPLACE.as_ref().map_or_else(
        || url.to_owned(),
        |re| re.replace_all(url, "https://").into_owned(),
    );
    replaced.replace("?w=640", "")
}

fn parse_mangas(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = select(".thcovering-video")?;
    let links = select("a.denomination")?;
    let images = select("img.xld")?;
    let mut mangas = Vec::new();
    for card in document.select(&cards) {
        let Some(link) = card.select(&links).next() else {
            continue;
        };
        let Some(href) = abs_url(base, link, "href") else {
            continue;
        };
        let Ok(parsed) = Url::parse(&href) else {
            continue;
        };
        mangas.push(SManga {
            url: parsed.path().to_owned(),
            title: Some(text(link)),
            thumbnail_url: card
                .select(&images)
                .next()
                .and_then(|image| abs_url(base, image, "src"))
                .map(|url| normalize_image_url(&url)),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document
            .select(&select("a.page-numbers.next")?)
            .next()
            .is_some(),
    })
}

fn parse_date(document: &Html) -> i64 {
    let html = document.html();
    let Some(captured) = DATE
        .as_ref()
        .and_then(|re| re.captures(&html))
        .and_then(|captures| captures.get(1))
    else {
        return 0;
    };
    DateTime::parse_from_rfc3339(captured.as_str()).map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for BaoBua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Category".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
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
        self.parse_mangas_page(&format!("{BASE_URL}/?page={page}"))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/search"))
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
            url.query_pairs_mut()
                .append_pair("q", query)
                .append_pair("page", &page.to_string());
            return self.parse_mangas_page(url.as_str()).await;
        }
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        match CATEGORIES.get(state).map(|(_, category)| *category) {
            Some(category) if !category.is_empty() => {
                let url = format!("{BASE_URL}/category/{category}?page={page}");
                self.parse_mangas_page(&url).await
            }
            _ => self.popular(page).await,
        }
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let request_url = response.url.clone();
        let document = Html::parse_document(&response.text());
        let base = base_url(&document, &request_url)?;
        let canonical = document
            .select(&select("link[rel=canonical]")?)
            .next()
            .and_then(|link| abs_url(&base, link, "href"));
        let chapter_url = canonical
            .and_then(|url| Url::parse(&url).ok())
            .map_or(request_url, |url| url.path().to_owned());
        let chapter = SChapter {
            url: chapter_url,
            name: "Gallery".to_owned(),
            chapter_number: 0.0,
            date_upload: parse_date(&document),
            ..SChapter::default()
        };
        manga.genre = Some(
            document
                .select(&select(".it-categories a")?)
                .map(text)
                .collect::<Vec<_>>()
                .join(", "),
        );
        manga.status = 2;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut pages: Vec<Page> = Vec::new();
        let mut url = format!("{BASE_URL}{}", chapter.url);
        loop {
            let (document, base) = self.get_doc(&url).await?;
            let offset = pages.len();
            for (index, image) in document.select(&select(IMAGE_SELECTOR)?).enumerate() {
                let image_url = abs_url(&base, image, "src").map(|url| normalize_image_url(&url));
                pages.push(Page {
                    index: i32::try_from(offset + index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url,
                    music_key: None,
                });
            }
            let next = document
                .select(&select("a.page-numbers")?)
                .find(|link| text(*link).contains("Next"))
                .and_then(|link| abs_url(&base, link, "href"));
            let Some(next) = next else {
                break;
            };
            url = next;
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

    fn source() -> BaoBua {
        BaoBua::new("all", Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0))
    }

    #[test]
    fn normalizes_wordpress_image_hosts() {
        assert_eq!(
            normalize_image_url("https://i2.wp.com/go.example.com/a.jpg?w=640"),
            "https://go.example.com/a.jpg"
        );
        assert_eq!(
            normalize_image_url("https://blogger.googleusercontent.com/a.jpg"),
            "https://blogger.googleusercontent.com/a.jpg"
        );
    }

    #[test]
    fn keeps_the_site_language() {
        assert_eq!(source().info.lang, "all");
    }
}
