mod dto;
mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterDto, ChapterImagesDto, ChapterPageDto, GenreDto, ImageDto, SeriesDetailsDto, SeriesDto,
    SeriesPageDto,
};
use crate::filters::{Browse, filter_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://magustoon.org";
const API_URL: &str = "https://api.magustoon.org/api";
const SOURCE_ID: i64 = 1_589_747_287_364_201_069;
const PREF_SHOW_LOCKED: &str = "pref_show_locked_chapters";
const RATE_PERMITS: usize = 3;
const RATE_SECONDS: u64 = 2;
const SEARCH_PER_PAGE: &str = "100";
const CHAPTER_PAGE_LIMIT: &str = "100";
const BROWSE_REFERER: &str = "https://magustoon.org/browse";

pub struct Magusmanga {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    show_locked: Mutex<bool>,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl Magusmanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Magus Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Magus Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
            show_locked: Mutex::new(false),
            genres: Mutex::new(None),
        }
    }

    fn shows_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|guard| *guard)
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: Url,
        referer: &str,
    ) -> Result<T, SourceError> {
        self.rate.wait(RATE_PERMITS, RATE_SECONDS);
        let request = Request::get(url.as_str()).header("Referer", referer);
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn browse(&self, page: i32, browse: Browse) -> Result<MangasPage, SourceError> {
        let mut query = vec![
            ("sort", browse.sort.to_owned()),
            ("order", browse.order.to_owned()),
        ];
        if let Some(status) = browse.status {
            query.push(("status", status.to_owned()));
        }
        if let Some(kind) = browse.kind {
            query.push(("type", kind.to_owned()));
        }
        if let Some(genre) = browse.genre {
            query.push(("genre", genre));
        }
        query.push(("page", page.to_string()));
        let url = api_url(&["v1", "series"], &query)?;
        let data: SeriesPageDto = self.get_json(url, BROWSE_REFERER).await?;
        Ok(series_page(&data))
    }

    async fn search_query(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        if query.encode_utf16().count() < 2 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let params = [
            ("q", query.to_owned()),
            ("perPage", SEARCH_PER_PAGE.to_owned()),
            ("page", page.to_string()),
        ];
        let url = api_url(&["v1", "series", "search"], &params)?;
        let data: SeriesPageDto = self.get_json(url, BROWSE_REFERER).await?;
        Ok(series_page(&data))
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let url = api_url(&["v1", "series", "genres"], &[])?;
        let genres: Vec<GenreDto> = self.get_json(url, BROWSE_REFERER).await?;
        if let Ok(mut guard) = self.genres.lock()
            && !genres.is_empty()
        {
            *guard = Some(genres);
        }
        Ok(())
    }

    async fn fetch_details(&self, slug: &str) -> Result<SeriesDetailsDto, SourceError> {
        let url = api_url(&["v1", "series", slug], &[])?;
        let referer = series_url(slug)?.to_string();
        self.get_json(url, &referer).await
    }

    async fn chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let referer = series_url(slug)?.to_string();
        let mut raw: Vec<ChapterDto> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut query = vec![("limit", CHAPTER_PAGE_LIMIT.to_owned())];
            if let Some(cursor) = &cursor {
                query.push(("cursor", cursor.clone()));
            }
            let url = api_url(&["v2", "series", slug, "chapters"], &query)?;
            let data: ChapterPageDto = self.get_json(url, &referer).await?;
            raw.extend(data.data);
            cursor = data.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let show_locked = self.shows_locked();
        Ok(raw
            .iter()
            .filter(|chapter| show_locked || !chapter.requires_purchase)
            .map(|chapter| chapter.to_schapter(slug))
            .collect())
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

fn series_page(data: &SeriesPageDto) -> MangasPage {
    MangasPage {
        mangas: data
            .data
            .iter()
            .filter(|series| !series.is_novel())
            .map(SeriesDto::to_smanga)
            .collect(),
        has_next_page: data.next.is_some(),
    }
}

fn api_url(segments: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(API_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("api url cannot be a base".to_owned()))?;
        path.extend(segments);
    }
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
    }
    Ok(url)
}

fn series_url(slug: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
        path.push("series").push(slug);
    }
    Ok(url)
}

fn slug_of(manga_url: &str) -> &str {
    manga_url
        .split_once('#')
        .map_or(manga_url, |(slug, _)| slug)
}

fn chapter_page_url(chapter: &SChapter) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.set_fragment(None);
    Ok(url)
}

fn page_number(file_name: &str) -> Option<u32> {
    let digits = file_name.strip_prefix("page-").unwrap_or(file_name);
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=6).contains(&count) {
        return None;
    }
    if !matches!(digits.as_bytes().get(count), Some(b'.' | b'_')) {
        return None;
    }
    digits[..count].parse().ok()
}

fn ordered_pages(mut images: Vec<ImageDto>) -> Result<Vec<Url>, SourceError> {
    images.sort_by_key(|image| image.order);
    let urls = images
        .iter()
        .map(|image| Url::parse(&image.url))
        .collect::<Result<Vec<Url>, _>>()
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let numbers: Vec<Option<u32>> = urls
        .iter()
        .map(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.next_back())
                .and_then(page_number)
        })
        .collect();
    if numbers.iter().any(Option::is_none) {
        return Ok(urls);
    }
    let mut numbered: Vec<(u32, Url)> = numbers.into_iter().flatten().zip(urls).collect();
    numbered.sort_by_key(|(number, _)| *number);
    Ok(numbered.into_iter().map(|(_, url)| url).collect())
}

fn switch_preference(show_locked: bool) -> Preference {
    Preference::SwitchPreference {
        key: Some(PREF_SHOW_LOCKED.to_owned()),
        title: Some("Show paid chapters".to_owned()),
        summary: None,
        visible: true,
        enabled: true,
        current_value: Some(show_locked),
        default: false,
    }
}

#[async_trait]
impl Source for Magusmanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(filter_list(Some(genres.as_slice())));
        }
        let _preload = self.load_genres().await;
        Ok(filter_list(None))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![switch_preference(self.shows_locked())])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(show) = value
            && let Ok(mut guard) = self.show_locked.lock()
        {
            *guard = show;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, Browse::with_sort("popular")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, Browse::with_sort("latest")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            return self.search_query(page, trimmed).await;
        }
        let genres = self.cached_genres();
        let browse = Browse::from_changes(filters, genres.as_deref());
        self.browse(page, browse).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url).to_owned();
        let manga = if fetch_details {
            let mut details = self.fetch_details(&slug).await?.to_smanga();
            details.initialized = true;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapter_list(&slug).await?
        } else {
            chapters
        };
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
        let manga_link = manga
            .map(|manga| series_url(slug_of(&manga.url)).map(|url| url.to_string()))
            .transpose()?;
        let chapter_urls: Vec<Option<String>> = chapters
            .iter()
            .map(|chapter| chapter_page_url(chapter).map(|url| Some(url.to_string())))
            .collect::<Result<_, _>>()?;
        Ok((manga_link, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = chapter_page_url(chapter)?;
        let segments: Vec<&str> = chapter_url
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect);
        let (Some(series), Some(chapter_slug)) =
            (segments.get(1).copied(), segments.get(2).copied())
        else {
            return Err(SourceError::Other("chapter url without slugs".to_owned()));
        };
        let url = api_url(&["v1", "series", series, "chapters", chapter_slug], &[])?;
        let data: ChapterImagesDto = self.get_json(url, chapter_url.as_str()).await?;
        Ok(ordered_pages(data.images)?
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.to_string()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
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
    fn page_numbers_come_from_the_file_name_prefix() {
        assert_eq!(page_number("page-012.webp"), Some(12));
        assert_eq!(page_number("7_final.png"), Some(7));
        assert_eq!(page_number("cover.jpg"), None);
        assert_eq!(page_number("1234567.jpg"), None);
    }

    #[test]
    fn slugs_drop_the_stored_id() {
        assert_eq!(slug_of("honey#273"), "honey");
        assert_eq!(slug_of("/zzzz-missing"), "/zzzz-missing");
    }

    #[test]
    fn series_urls_encode_the_slug_as_one_segment() {
        let url = series_url("/zzzz").expect("url");
        assert_eq!(url.as_str(), "https://magustoon.org/series/%2Fzzzz");
    }
}
