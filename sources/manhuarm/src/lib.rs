mod data;
mod filters;
mod html;
mod parse;
mod preferences;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::FilterSet;
use crate::html::doc_base_url;
use crate::parse::{
    has_next_page, parse_archive_cards, parse_chapters, parse_details, parse_mtl_cards,
};
use crate::preferences::Preferences;
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const ORIGIN_LANG: &str = "en";
const TRANSLATION_AVAILABILITY: i64 = 1_757_376_000_000;

pub struct Manhuarm {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    filter_set: FilterSet,
    preferences: Preferences,
}

impl Manhuarm {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        let filter_set = FilterSet::for_quirks(&config.quirks);
        let preferences = Preferences::new(&config.lang);
        Self {
            config,
            info,
            net,
            now,
            filter_set,
            preferences,
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn is_mangamtl(&self) -> bool {
        self.config.quirks.contains(&Quirk::MangaMtlArchive)
    }

    fn target_lang(&self) -> &str {
        if self.config.lang == "pt-BR" {
            "pt"
        } else {
            &self.config.lang
        }
    }

    fn archive_url(&self, page: i32, sort: &str) -> String {
        let path = if page == 1 {
            "/manga/".to_owned()
        } else {
            format!("/manga/page/{page}/")
        };
        let param = if self.is_mangamtl() {
            "m_orderby"
        } else {
            "sort"
        };
        format!("{}{path}?{param}={sort}", self.config.base_url)
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("s", query)
                .append_pair("post_type", "wp-manga");
            for (key, value) in self.filter_set.url_params(filters) {
                pairs.append_pair(key, &value);
            }
            if page > 1 {
                pairs.append_pair("pg", &page.to_string());
            }
        }
        Ok(url)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn archive(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(self.archive_url(page, sort)).await?;
        let (mangas, next) = if self.is_mangamtl() {
            (parse_mtl_cards(&doc, &base)?, "link[rel=next]")
        } else {
            (parse_archive_cards(&doc, &base)?, "a.next")
        };
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&doc, next)?,
        })
    }

    async fn fetch_update(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: self.visible_chapters(chapters),
            related: None,
        })
    }

    fn visible_chapters(&self, chapters: Vec<SChapter>) -> Vec<SChapter> {
        if self.target_lang() == ORIGIN_LANG {
            return chapters;
        }
        chapters
            .into_iter()
            .filter(|chapter| chapter.date_upload > TRANSLATION_AVAILABILITY)
            .collect()
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first().copied() != Some("manga") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/manga/{slug}/"),
            ..SManga::default()
        };
        Ok(Some(self.fetch_update(manga).await?.manga))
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Manhuarm {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.archive(1, "trending").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.archive(1, "latest").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = self.search_url(page, query, filters)?;
        let (doc, base) = self.get_doc(url.to_string()).await?;
        Ok(MangasPage {
            mangas: parse_archive_cards(&doc, &base)?,
            has_next_page: has_next_page(&doc, "a.mrm-pager__btn[rel=next]")?,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.filter_set.filters())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, _chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        _page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences.list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences.set(position, value))
    }
}
