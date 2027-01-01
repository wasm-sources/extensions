mod date;
mod html;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{doc_base_url, strip_domain};
use crate::parse::{parse_chapters, parse_details, parse_manga_list, parse_pages, parse_tags};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SEARCH_HINT: &str = "Ignored with text search";
const SORT_VALUES: [(&str, &str); 3] = [("Latest", ""), ("Views", "views"), ("A-Z", "name")];

pub struct Manga18 {
    config: Site,
    info: SourceInfo,
    net: Net,
    tags: Mutex<Option<Vec<(String, String)>>>,
}

impl Manga18 {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let id = config.id;
        let info = SourceInfo {
            id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            tags: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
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

    async fn fetch_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let first_segment = url.path_segments().and_then(|mut segments| segments.next());
        if first_segment != Some("manhwa") {
            return Ok(None);
        }
        let (doc, doc_base) = self.get_doc(url.to_string()).await?;
        let mut details = parse_details(&doc, &doc_base)?;
        details.url = strip_domain(url.as_str());
        Ok(Some(details))
    }

    async fn load_tags(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Ok(guard) = self.tags.lock()
            && let Some(tags) = guard.as_ref()
        {
            return Ok(tags.clone());
        }
        let (doc, _) = self
            .get_doc(format!("{}/list-manga/1", self.config.base_url))
            .await?;
        let mut tags = vec![(String::new(), String::new())];
        tags.extend(parse_tags(&doc)?);
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(tags.clone());
        }
        Ok(tags)
    }

    fn cached_tags(&self) -> Option<Vec<(String, String)>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
    }

    async fn selected_tag(&self, filters: &[FilterChange]) -> Result<Option<String>, SourceError> {
        let Some(state) = filters
            .iter()
            .find(|change| change.position == 3)
            .and_then(|change| change.select_state)
        else {
            return Ok(None);
        };
        let state = usize::try_from(state).unwrap_or(0);
        let tags = self.load_tags().await?;
        let slug = tags
            .get(state)
            .map_or_else(String::new, |(_, slug)| slug.clone());
        Ok((!slug.is_empty()).then_some(slug))
    }

    fn selected_sort(filters: &[FilterChange]) -> Option<&'static str> {
        let state = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)?;
        let state = usize::try_from(state).ok()?;
        let (_, value) = SORT_VALUES.get(state)?;
        (!value.is_empty()).then_some(*value)
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        tag: Option<&str>,
        sort: Option<&str>,
    ) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        let page = page.to_string();
        if !query.is_empty() || tag.is_none() {
            url.path_segments_mut()
                .map_err(|()| {
                    SourceError::Other("cannot build a path for the base url".to_owned())
                })?
                .push("list-manga")
                .push(&page);
            url.query_pairs_mut().append_pair("search", query.trim());
        } else if let Some(slug) = tag {
            url.path_segments_mut()
                .map_err(|()| {
                    SourceError::Other("cannot build a path for the base url".to_owned())
                })?
                .push("manga-list")
                .push(slug)
                .push(&page);
            if let Some(order_by) = sort {
                url.query_pairs_mut().append_pair("order_by", order_by);
            }
        }
        Ok(url)
    }

    async fn build_filters(&self) -> Vec<Filter> {
        if !self.config.get_available_tags {
            return Vec::new();
        }
        if self.cached_tags().is_none() {
            let _preload = self.load_tags().await;
            return vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }];
        }
        let tag_values = self
            .cached_tags()
            .unwrap_or_default()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        vec![
            Filter::Header {
                name: SEARCH_HINT.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORT_VALUES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tags".to_owned(),
                values: tag_values,
                default: 0,
            },
        ]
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
impl Source for Manga18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.base()?;
        let page = page.to_string();
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build a path for the base url".to_owned()))?
            .push("list-manga")
            .push(&page);
        url.query_pairs_mut().append_pair("order_by", "views");
        self.fetch_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.base()?;
        let page = page.to_string();
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build a path for the base url".to_owned()))?
            .push("list-manga")
            .push(&page);
        self.fetch_list(&url).await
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
        let tag = if query.is_empty() {
            self.selected_tag(filters).await?
        } else {
            None
        };
        let sort = Self::selected_sort(filters);
        let url = self.search_url(page, query, tag.as_deref(), sort)?;
        self.fetch_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &self.config.base_url)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_match_the_theme() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Manga18::new(
            sites::site("eighteenporncomic").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            source.search_url(1, " love ", None, None)?.as_str(),
            "https://18porncomic.com/list-manga/1?search=love"
        );
        assert_eq!(
            source.search_url(2, "", None, None)?.as_str(),
            "https://18porncomic.com/list-manga/2?search="
        );
        assert_eq!(
            source
                .search_url(3, "", Some("harem"), Some("views"))?
                .as_str(),
            "https://18porncomic.com/manga-list/harem/3?order_by=views"
        );
        assert_eq!(
            source.search_url(1, "", Some("harem"), None)?.as_str(),
            "https://18porncomic.com/manga-list/harem/1"
        );
        Ok(())
    }

    #[tokio::test]
    async fn filters_stay_empty_when_tags_disabled() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Manga18::new(sites::site("hanman18").unwrap(), net, clock);
        assert_eq!(source.filters().await?, Vec::new());
        Ok(())
    }

    #[tokio::test]
    async fn filter_fetching_sites_show_the_hint_until_loaded() -> Result<(), SourceError> {
        let net = Net::Tape("unused-tape".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Manga18::new(sites::site("eighteenporncomic").unwrap(), net, clock);
        let filters = source.filters().await?;
        assert!(
            matches!(filters.as_slice(), [Filter::Header { name }] if name == FILTER_HINT),
            "unexpected filters: {filters:?}"
        );
        Ok(())
    }
}
