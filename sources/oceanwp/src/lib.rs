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
use crate::parse::{
    FilterData, parse_details, parse_filter_data, parse_pages, parse_popular, parse_search,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SEARCH_TEXT_HEADER: &str = "Filter tidak bisa dikombinasikan dengan pencarian teks";
const COMBINE_HEADER: &str = "Filter di bawah ini tidak bisa dikombinasikan satu sama lain";
const DEFAULT_OPTION: &str = "Default";

pub struct OceanWp {
    config: Site,
    info: SourceInfo,
    net: Net,
    filter_data: Mutex<Option<FilterData>>,
}

impl OceanWp {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: false,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            filter_data: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn page_url(&self, page: i32) -> Result<String, SourceError> {
        let mut url = self.base()?;
        if page > 1 {
            let page_str = page.to_string();
            url.path_segments_mut()
                .map_err(|()| {
                    SourceError::Other("cannot build a path for the base url".to_owned())
                })?
                .extend(["page", &page_str, ""]);
        }
        Ok(url.into())
    }

    fn query_search_url(&self, query: &str, page: i32) -> Result<String, SourceError> {
        let mut url = self.base()?;
        if page > 1 {
            let page_str = page.to_string();
            url.path_segments_mut()
                .map_err(|()| {
                    SourceError::Other("cannot build a path for the base url".to_owned())
                })?
                .extend(["page", &page_str, ""]);
        }
        url.query_pairs_mut().append_pair("s", query);
        Ok(url.into())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response.url))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        let has_non_empty_segment = url
            .path_segments()
            .is_some_and(|mut segments| segments.any(|segment| !segment.is_empty()));
        if url.host_str() != base.host_str() || !has_non_empty_segment {
            return Ok(None);
        }
        let (doc, doc_base, _) = self.get_doc(url.to_string()).await?;
        let mut details = parse_details(&doc, &doc_base)?;
        details.url = strip_domain(url.as_str());
        Ok(Some(details))
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_filter_data(&self) -> Result<FilterData, SourceError> {
        if let Some(data) = self.cached_filter_data() {
            return Ok(data);
        }
        let (doc, base, _) = self.get_doc(self.base()?.into()).await?;
        let data = parse_filter_data(&doc, &base, self.config.has_tag_filter)?;
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    fn filter_positions(&self, data: &FilterData) -> (Option<i32>, Option<i32>) {
        let has_cats = !data.categories.is_empty();
        let has_tags = !data.tags.is_empty();
        let mut pos = 1;
        if has_cats && has_tags {
            pos += 1;
        }
        pos += 1;
        let cat_pos = if has_cats {
            let p = pos;
            pos += 1;
            Some(p)
        } else {
            None
        };
        let tag_pos = if has_tags && self.config.has_tag_filter {
            Some(pos)
        } else {
            None
        };
        (cat_pos, tag_pos)
    }

    async fn selected_filter_url(
        &self,
        filters: &[FilterChange],
        page: i32,
    ) -> Result<Option<String>, SourceError> {
        if filters.is_empty() {
            return Ok(None);
        }
        let data = self.load_filter_data().await?;
        let (cat_pos, tag_pos) = self.filter_positions(&data);
        if let Some(pos) = cat_pos
            && let Some(state) = select_state(filters, pos)
            && state > 0
            && let Some((_, url)) = data.categories.get(state - 1)
        {
            return Ok(Some(paginate_filter_url(url, page)));
        }
        if let Some(pos) = tag_pos
            && let Some(state) = select_state(filters, pos)
            && state > 0
            && let Some((_, url)) = data.tags.get(state - 1)
        {
            return Ok(Some(paginate_filter_url(url, page)));
        }
        Ok(None)
    }

    async fn build_filters(&self) -> Vec<Filter> {
        let Some(data) = self.cached_filter_data() else {
            let _preload = self.load_filter_data().await;
            return vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }];
        };
        let has_cats = !data.categories.is_empty();
        let has_tags = !data.tags.is_empty();
        let mut filters = vec![Filter::Header {
            name: SEARCH_TEXT_HEADER.to_owned(),
        }];
        if has_cats && has_tags {
            filters.push(Filter::Header {
                name: COMBINE_HEADER.to_owned(),
            });
        }
        filters.push(Filter::Separator {
            name: String::new(),
        });
        if has_cats {
            let mut values = vec![DEFAULT_OPTION.to_owned()];
            values.extend(data.categories.into_iter().map(|(name, _)| name));
            filters.push(Filter::Select {
                name: "Category".to_owned(),
                values,
                default: 0,
            });
        }
        if has_tags && self.config.has_tag_filter {
            let mut values = vec![DEFAULT_OPTION.to_owned()];
            values.extend(data.tags.into_iter().map(|(name, _)| name));
            filters.push(Filter::Select {
                name: "Tag".to_owned(),
                values,
                default: 0,
            });
        }
        filters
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

fn select_state(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn paginate_filter_url(base: &str, page: i32) -> String {
    if page > 1 {
        format!("{base}page/{page}/")
    } else {
        base.to_owned()
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for OceanWp {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.page_url(page)?;
        let (doc, base, _) = self.get_doc(url).await?;
        parse_popular(&doc, &base)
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
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = if !query.is_empty() {
            self.query_search_url(query, page)?
        } else if let Some(filter_url) = self.selected_filter_url(filters, page).await? {
            filter_url
        } else {
            self.page_url(page)?
        };
        let (doc, base, _) = self.get_doc(url).await?;
        parse_search(&doc, &base)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            let (doc, base, _) = self.get_doc(self.manga_url(&manga)).await?;
            parse_details(&doc, &base)?
        } else {
            manga.clone()
        };
        details.initialized = true;
        let chapter = SChapter {
            url: strip_domain(&manga.url),
            name: "Chapter 1".to_owned(),
            chapter_number: -1.0,
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let (doc, base, location) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base, &location)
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
    fn urls_match_the_theme() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = OceanWp::new(
            sites::site("hentaicrot").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(source.page_url(1)?, "https://hentaicrot.com/");
        assert_eq!(source.page_url(2)?, "https://hentaicrot.com/page/2/");
        assert_eq!(
            source.query_search_url("love", 1)?,
            "https://hentaicrot.com/?s=love"
        );
        assert_eq!(
            source.query_search_url("love", 2)?,
            "https://hentaicrot.com/page/2/?s=love"
        );
        assert_eq!(
            paginate_filter_url("https://hentaicrot.com/category/action/", 1),
            "https://hentaicrot.com/category/action/"
        );
        assert_eq!(
            paginate_filter_url("https://hentaicrot.com/category/action/", 3),
            "https://hentaicrot.com/category/action/page/3/"
        );
        Ok(())
    }

    #[tokio::test]
    async fn filters_show_hint_until_loaded() -> Result<(), SourceError> {
        let net = Net::Tape("unused-tape".into());
        let clock: Clock = Arc::new(|| 0);
        let source = OceanWp::new(sites::site("hentaicrot").unwrap(), net, clock);
        let filters = source.filters().await?;
        assert!(
            matches!(filters.as_slice(), [Filter::Header { name }] if name == FILTER_HINT),
            "unexpected filters: {filters:?}"
        );
        Ok(())
    }
}
