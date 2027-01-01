#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;
mod parse;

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

use crate::html::doc_base_url;
use crate::parse::{parse_details, parse_listing, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://babesource.com";
const SOURCE_ID: i64 = 1_392_050_123_569_941_796;
const GATE_PATH: &str = "searchgate.php";
const SORT_NAME: &str = "Sort (Top rated: all galleries only)";
const SORT_OPTIONS: &[SortOption; 3] = &[
    SortOption {
        title: "Most viewed",
        global_path: "most-viewed",
        list_path: "views",
    },
    SortOption {
        title: "Newest",
        global_path: "newest",
        list_path: "newest",
    },
    SortOption {
        title: "Top rated",
        global_path: "top-rated",
        list_path: "views",
    },
];

struct SortOption {
    title: &'static str,
    global_path: &'static str,
    list_path: &'static str,
}

pub struct BabeSource {
    info: SourceInfo,
    net: Net,
    search_path: Mutex<Option<(String, Url)>>,
}

impl BabeSource {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BabeSource".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("BabeSource ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            search_path: Mutex::new(None),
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

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn resolve_search(&self, query: &str) -> Result<Option<Url>, SourceError> {
        if let Ok(cache) = self.search_path.lock()
            && let Some((cached_query, url)) = cache.as_ref()
            && cached_query == query
        {
            return Ok(Some(url.clone()));
        }

        let mut gate = Url::parse(&format!("{BASE_URL}/{GATE_PATH}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        gate.query_pairs_mut()
            .append_pair("mode", "search")
            .append_pair("type", "photos")
            .append_pair("q", query);
        let response = self.net.send(Request::get(gate.as_str())).await?;
        let Some(location) = response.header("location") else {
            return Err(SourceError::Http {
                code: response.code,
            });
        };
        let resolved = gate
            .join(location)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if resolved
            .path_segments()
            .and_then(|mut segments| segments.next())
            != Some("search")
        {
            return Ok(None);
        }
        if let Ok(mut cache) = self.search_path.lock() {
            *cache = Some((query.to_owned(), resolved.clone()));
        }
        Ok(Some(resolved))
    }

    async fn get_listing(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let page_url = page_url(url, page)?;
        let (doc, base) = self.get_doc(page_url.as_str()).await?;
        parse_listing(&doc, &base)
    }
}

fn page_url(url: &Url, page: i32) -> Result<Url, SourceError> {
    let mut url = url.clone();
    if page <= 1 {
        return Ok(url);
    }
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("invalid listing url".to_owned()))?
        .pop_if_empty()
        .push(&format!("page{page}.html"));
    Ok(url)
}

fn sorted_url(url: &Url, sort: usize) -> Result<Url, SourceError> {
    let option = SORT_OPTIONS.get(sort).unwrap_or(&SORT_OPTIONS[0]);
    let mut url = url.clone();
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("invalid listing url".to_owned()))?
        .pop_if_empty()
        .push(option.list_path)
        .push("");
    Ok(url)
}

fn sort_state(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for BabeSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: SORT_NAME.to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|option| option.title.to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/{}/", SORT_OPTIONS[0].global_path))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        self.get_listing(&url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/{}/", SORT_OPTIONS[1].global_path))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        self.get_listing(&url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = sort_state(filters);
        let list_url = if query.trim().is_empty() {
            let option = SORT_OPTIONS.get(sort).unwrap_or(&SORT_OPTIONS[0]);
            Url::parse(&format!("{BASE_URL}/{}/", option.global_path))
                .map_err(|error| SourceError::Other(error.to_string()))?
        } else {
            let Some(url) = self.resolve_search(query.trim()).await? else {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            };
            sorted_url(&url, sort)?
        };
        self.get_listing(&list_url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let (details, chapter) = parse_details(&doc, &base, &manga)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        parse_pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
    fn page_url_appends_the_page_segment() -> Result<(), SourceError> {
        let url = Url::parse("https://babesource.com/most-viewed/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        assert_eq!(
            page_url(&url, 1)?.as_str(),
            "https://babesource.com/most-viewed/"
        );
        assert_eq!(
            page_url(&url, 2)?.as_str(),
            "https://babesource.com/most-viewed/page2.html"
        );
        let search = Url::parse("https://babesource.com/search/photos/love/views/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        assert_eq!(
            page_url(&search, 2)?.as_str(),
            "https://babesource.com/search/photos/love/views/page2.html"
        );
        Ok(())
    }

    #[test]
    fn sorted_url_appends_the_sort_segment() -> Result<(), SourceError> {
        let url = Url::parse("https://babesource.com/search/photos/love/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        assert_eq!(
            sorted_url(&url, 0)?.as_str(),
            "https://babesource.com/search/photos/love/views/"
        );
        assert_eq!(
            sorted_url(&url, 1)?.as_str(),
            "https://babesource.com/search/photos/love/newest/"
        );
        assert_eq!(
            sorted_url(&url, 9)?.as_str(),
            "https://babesource.com/search/photos/love/views/"
        );
        Ok(())
    }

    #[test]
    fn sort_state_defaults_to_the_first_option() {
        assert_eq!(sort_state(&[]), 0);
        assert_eq!(
            sort_state(&[FilterChange {
                position: 0,
                select_state: Some(2),
                ..FilterChange::default()
            }]),
            2
        );
        assert_eq!(
            sort_state(&[FilterChange {
                position: 3,
                select_state: Some(2),
                ..FilterChange::default()
            }]),
            0
        );
    }
}
