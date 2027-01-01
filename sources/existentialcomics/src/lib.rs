#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://existentialcomics.com";
const SOURCE_ID: i64 = 684_582_342_346_256_208;
const MANGA_URL: &str = "/archive/byDate";
const THUMBNAIL_URL: &str = "https://i.ibb.co/pykMVYM/existential-comics.png";

pub struct ExistentialComics {
    info: SourceInfo,
    net: Net,
}

impl ExistentialComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Existential Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Existential Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: MANGA_URL.to_owned(),
            title: Some("Existential Comics".to_owned()),
            thumbnail_url: Some(THUMBNAIL_URL.to_owned()),
            artist: Some("Corey Mohler".to_owned()),
            author: Some("Corey Mohler".to_owned()),
            description: Some(
                "A philosophy comic about the inevitable anguish of living a brief life in an absurd world. Also Jokes."
                    .to_owned(),
            ),
            genre: None,
            status: 1,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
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

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn url_without_domain(value: &str) -> String {
    let trimmed = value.trim();
    if let Ok(url) = Url::parse(trimmed) {
        let mut path = url.path().to_owned();
        if let Some(query) = url.query() {
            path.push('?');
            path.push_str(query);
        }
        path
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn response_base(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
}

fn chapter_number(url: &str) -> f32 {
    url.rsplit('/')
        .next()
        .unwrap_or_default()
        .parse()
        .unwrap_or(0.0)
}

#[async_trait]
impl Source for ExistentialComics {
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
        Ok(MangasPage::default())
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
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let item_sel = selector("div#date-comics ul li")?;
        let link_sel = selector("a")?;
        let mut seen = HashSet::new();
        let mut chapter_list = Vec::new();
        for element in doc.select(&item_sel) {
            let Some(link) = element.select(&link_sel).next() else {
                continue;
            };
            let url = url_without_domain(link.attr("href").unwrap_or_default());
            if !seen.insert(url.clone()) {
                continue;
            }
            chapter_list.push(SChapter {
                chapter_number: chapter_number(&url),
                url,
                name: jsoup_text(link),
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            });
        }
        chapter_list.reverse();
        Ok(MangaUpdate {
            manga,
            chapters: chapter_list,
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
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let base = response_base(&response.url)?;
        let doc = Html::parse_document(&response.text());
        let image_sel = selector(".comicImg")?;
        Ok(doc
            .select(&image_sel)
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
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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
    fn strips_the_site_origin_from_recorded_links() {
        assert_eq!(
            url_without_domain("https://existentialcomics.com/comic/683"),
            "/comic/683"
        );
        assert_eq!(url_without_domain("/comic/12"), "/comic/12");
        assert_eq!(url_without_domain("comic/12"), "/comic/12");
    }

    #[test]
    fn reads_the_chapter_number_from_the_url_tail() {
        assert_eq!(chapter_number("/comic/683"), 683.0);
        assert_eq!(chapter_number("/comic/es/15"), 15.0);
        assert_eq!(chapter_number("/comic/about"), 0.0);
        assert_eq!(chapter_number("/comic/"), 0.0);
    }
}
