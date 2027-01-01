mod dto;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::CatalogDto;
use crate::parse::{Genre, doc_base};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://omicaso.org";
const PAGE_SIZE: &str = "20";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SORT_POSITION: i32 = 0;
const MODE_POSITION: i32 = 1;
const GENRE_POSITION: i32 = 2;
const SORT_OPTIONS: &[(&str, &str)] = &[("Latest update", "updated"), ("Newest", "created")];
const MODE_OPTIONS: &[(&str, &str)] = &[("All", "all"), ("General", "general"), ("Adult", "adult")];

pub struct Omicaso {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl Omicaso {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_347_711_054_392_056_906,
                name: "Omicaso".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Omicaso ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let (doc, _) = self.get_doc(format!("{BASE_URL}/")).await?;
        let genres = parse::parse_genres(&doc)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
        Ok(())
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response: Response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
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

fn build_filters(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Sort".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Audience".to_owned(),
            values: MODE_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ];
    if let Some(genres) = genres {
        filters.push(Filter::Select {
            name: "Genre".to_owned(),
            values: std::iter::once("All".to_owned())
                .chain(genres.iter().map(|genre| genre.name.clone()))
                .collect(),
            default: 0,
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

fn selected_uri_part(
    filters: &[FilterChange],
    position: i32,
    options: &[(&str, &'static str)],
) -> Option<&'static str> {
    let state = filters
        .iter()
        .find(|change| change.position == position)?
        .select_state?;
    options
        .get(usize::try_from(state).ok()?)
        .map(|(_, part)| *part)
}

fn selected_genre(filters: &[FilterChange], genres: &[Genre]) -> Option<String> {
    let state = filters
        .iter()
        .find(|change| change.position == GENRE_POSITION)?
        .select_state?;
    let index = usize::try_from(state).ok()?.checked_sub(1)?;
    genres
        .get(index)
        .map(|genre| genre.value.clone())
        .filter(|value| !value.is_empty())
}

fn url_with_query(base: &str, pairs: &[(&str, &str)]) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    format!("{base}?{query}")
}

fn search_url(page: i32, query: &str, mode: &str, sort: &str, genre: Option<&str>) -> String {
    let page = page.to_string();
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer
        .append_pair("page", &page)
        .append_pair("limit", PAGE_SIZE)
        .append_pair("mode", mode)
        .append_pair("sort", sort);
    if let Some(genre) = genre {
        serializer.append_pair("genre", genre);
    }
    let query = query.trim();
    if !query.is_empty() {
        serializer.append_pair("q", query);
    }
    format!("{BASE_URL}/api/manga.php?{}", serializer.finish())
}

fn slug_of(url: &str) -> &str {
    url.trim_matches('/').rsplit('/').next().unwrap_or_default()
}

fn manga_page_url(slug: &str) -> String {
    format!("{BASE_URL}/manga.php?slug={slug}")
}

#[async_trait]
impl Source for Omicaso {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(build_filters(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(build_filters(None))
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
        let url = url_with_query(
            &format!("{BASE_URL}/api/manga.php"),
            &[("page", "1"), ("limit", "1"), ("mode", "all")],
        );
        let catalog: CatalogDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: catalog
                .sections
                .trending
                .all
                .iter()
                .map(parse::to_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres().unwrap_or_default();
        let mode = selected_uri_part(filters, MODE_POSITION, MODE_OPTIONS).unwrap_or("all");
        let sort = selected_uri_part(filters, SORT_POSITION, SORT_OPTIONS).unwrap_or("updated");
        let genre = selected_genre(filters, &genres);
        let url = search_url(page, query, mode, sort, genre.as_deref());
        let catalog: CatalogDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: catalog.items.iter().map(parse::to_manga).collect(),
            has_next_page: catalog.has_more,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url);
        let (doc, base) = self
            .get_doc(format!("{}&order=desc", manga_page_url(slug)))
            .await?;
        Ok(MangaUpdate {
            manga: parse::parse_details(&doc, &base, slug)?,
            chapters: parse::parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| manga_page_url(slug_of(&manga.url)));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        parse::parse_pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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
    fn search_url_orders_parameters_like_the_site_api() {
        assert_eq!(
            search_url(2, " love ", "all", "updated", None),
            "https://omicaso.org/api/manga.php?page=2&limit=20&mode=all&sort=updated&q=love"
        );
        assert_eq!(
            search_url(1, "  ", "adult", "created", Some("42")),
            "https://omicaso.org/api/manga.php?page=1&limit=20&mode=adult&sort=created&genre=42"
        );
    }

    #[test]
    fn slug_is_the_last_path_segment() {
        assert_eq!(slug_of("/comik/some-slug/"), "some-slug");
        assert_eq!(slug_of("plain"), "plain");
        assert_eq!(manga_page_url("x"), "https://omicaso.org/manga.php?slug=x");
    }
}
