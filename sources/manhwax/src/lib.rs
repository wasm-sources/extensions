mod dto;
mod html;
mod parse;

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

use crate::dto::{ChapterDto, GenreDto};
use crate::html::base_url_of;
use crate::parse::{parse_chapters, parse_details, parse_genres, parse_manga_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwax.pro";
const SOURCE_ID: i64 = 6_800_665_234_733_328_599;
const SORT_NAME: &str = "Sort";
const GENRE_NAME: &str = "Genre";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SORTS: &[(&str, Option<&str>)] = &[
    ("Popular", Some("popular")),
    ("Latest", None),
    ("Top Rated", Some("rating")),
];

pub struct ManhwaX {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl ManhwaX {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("ManhwaX (unoriginal) ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ManhwaX (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/tags")).await?;
        let genres = parse_genres(&doc, &base)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
        Ok(())
    }

    fn sort_value(filters: &[FilterChange]) -> Option<String> {
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        usize::try_from(state)
            .ok()
            .and_then(|index| SORTS.get(index).copied())
            .and_then(|(_, value)| value.map(str::to_owned))
    }

    fn genre_slug(filters: &[FilterChange], genres: Option<&[GenreDto]>) -> Option<String> {
        let genres = genres?;
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)?;
        usize::try_from(state)
            .ok()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| genres.get(index))
            .map(|genre| genre.slug.clone())
    }

    fn list_url(
        page: i32,
        query: Option<&str>,
        sort: Option<&str>,
        genre: Option<&str>,
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/manga-list"))
            .map_err(|error| SourceError::Other(format!("invalid list url: {error}")))?;
        let mut params: Vec<(&str, String)> = Vec::new();
        if page > 1 {
            params.push(("page", page.to_string()));
        }
        if let Some(query) = query {
            params.push(("q", query.to_owned()));
        }
        if let Some(genre) = genre {
            params.push(("genre", genre.to_owned()));
        }
        if let Some(sort) = sort {
            params.push(("sort", sort.to_owned()));
        }
        if !params.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in params {
                pairs.append_pair(key, &value);
            }
        }
        Ok(url.into())
    }

    fn unloaded_filters() -> Vec<Filter> {
        vec![
            Filter::Select {
                name: SORT_NAME.to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ]
    }

    fn build_filters(genres: &[GenreDto]) -> Vec<Filter> {
        let mut filters = vec![Filter::Select {
            name: SORT_NAME.to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        }];
        if !genres.is_empty() {
            let mut values = vec!["All".to_owned()];
            values.extend(genres.iter().map(|genre| genre.name.clone()));
            filters.push(Filter::Select {
                name: GENRE_NAME.to_owned(),
                values,
                default: 0,
            });
        }
        filters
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
}

#[async_trait]
impl Source for ManhwaX {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(Self::build_filters(&genres));
        }
        let _preload = self.load_genres().await;
        Ok(Self::unloaded_filters())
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
        let url = Self::list_url(page, None, Some("popular"), None)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(page, None, None, None)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !filters.is_empty() && self.cached_genres().is_none() {
            let _preload = self.load_genres().await;
        }
        let trimmed = query.trim();
        let query = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        let sort = Self::sort_value(filters);
        let genres = self.cached_genres();
        let genre = Self::genre_slug(filters, genres.as_deref());
        let url = Self::list_url(page, query, sort.as_deref(), genre.as_deref())?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let chapters = parse_chapters(&doc, &base)?;
        let mut updated = parse_details(&doc, &base, manga)?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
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
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let parsed = Url::parse(&chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let segments: Vec<String> = parsed
            .path_segments()
            .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
        let Some((slug, chapter_slug)) = segments.get(1).zip(segments.get(2)) else {
            return Err(SourceError::Other("invalid chapter path".to_owned()));
        };
        let mut api_url = Url::parse(&format!("{BASE_URL}/api/chapter"))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        api_url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("api url cannot have path segments".to_owned()))?
            .push(slug)
            .push(chapter_slug);
        let response = self.net.send(Request::get(api_url)).await?.success()?;
        let dto: ChapterDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid chapter json: {error}")))?;
        let mut pages = Vec::with_capacity(dto.images.len());
        for (index, image) in dto.images.into_iter().enumerate() {
            let mut image_url = Url::parse(&format!("{BASE_URL}/api/img"))
                .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
            image_url.query_pairs_mut().append_pair("url", &image);
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.into()),
                music_key: None,
            });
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

    #[test]
    fn list_urls_add_the_parameters_in_the_original_order() {
        assert_eq!(
            ManhwaX::list_url(1, None, Some("popular"), None)
                .ok()
                .as_deref(),
            Some("https://manhwax.pro/manga-list?sort=popular")
        );
        assert_eq!(
            ManhwaX::list_url(2, Some("love"), Some("popular"), None)
                .ok()
                .as_deref(),
            Some("https://manhwax.pro/manga-list?page=2&q=love&sort=popular")
        );
        assert_eq!(
            ManhwaX::list_url(1, None, None, None).ok().as_deref(),
            Some("https://manhwax.pro/manga-list")
        );
    }

    #[test]
    fn sort_filters_map_to_the_recorded_values() {
        let change = |state| FilterChange {
            position: 0,
            select_state: Some(state),
            text_state: None,
            check_box_state: None,
            tri_state: None,
            sort_state: None,
            group_change: None,
        };
        assert_eq!(ManhwaX::sort_value(&[change(1)]), None);
        assert_eq!(ManhwaX::sort_value(&[change(2)]).as_deref(), Some("rating"));
        assert_eq!(ManhwaX::sort_value(&[]).as_deref(), Some("popular"));
    }

    #[test]
    fn genre_filters_skip_the_all_option() {
        let genres = vec![GenreDto {
            name: "Adult".to_owned(),
            slug: "adult".to_owned(),
        }];
        let change = |state| FilterChange {
            position: 1,
            select_state: Some(state),
            text_state: None,
            check_box_state: None,
            tri_state: None,
            sort_state: None,
            group_change: None,
        };
        assert_eq!(ManhwaX::genre_slug(&[change(0)], Some(&genres)), None);
        assert_eq!(
            ManhwaX::genre_slug(&[change(1)], Some(&genres)).as_deref(),
            Some("adult")
        );
    }
}
