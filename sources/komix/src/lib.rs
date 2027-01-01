mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BrowseDto, GenreDto, GenresDto, MangaPageDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://komix.to";
const SOURCE_ID: i64 = 6_862_842_453_918_709_699;
const SOURCE_NAME: &str = "Komix";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PAGE_SIZE: i32 = 60;

const SORTS: &[(&str, &str)] = &[
    ("Most Popular", ""),
    ("Latest Update", "date"),
    ("Recently Added", "new"),
    ("Highest Rated", "rating"),
    ("A → Z", "az"),
    ("Z → A", "za"),
    ("Best match", "relevance"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Any", ""),
    ("Releasing", "ongoing"),
    ("Completed", "completed"),
    ("On Hiatus", "hiatus"),
    ("Cancelled", "dropped"),
];
const TYPES: &[(&str, &str)] = &[
    ("Any", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

pub struct Komix {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl Komix {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            genres: Mutex::new(None),
        }
    }

    fn base() -> Result<Url, SourceError> {
        Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/title/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn browse(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: BrowseDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid browse json: {error}")))?;
        let base = Self::base()?;
        Ok(MangasPage {
            mangas: data
                .results
                .iter()
                .map(|manga| manga.to_smanga(&base))
                .collect(),
            has_next_page: data.page * PAGE_SIZE < data.total_count,
        })
    }

    fn browse_url(
        page: i32,
        query: &str,
        sort: usize,
        genre: Option<usize>,
        status: usize,
        kind: usize,
        genres: Option<&[GenreDto]>,
    ) -> String {
        let mut url = format!("{BASE_URL}/api/page-data/browse");
        let mut params: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("q", query.trim().to_owned()));
        }
        if let Some((_, value)) = SORTS.get(sort).filter(|(_, value)| !value.is_empty()) {
            params.push(("sort", (*value).to_owned()));
        }
        if let Some(index) = genre
            && let Some(genre) = genres.and_then(|genres| genres.get(index))
        {
            params.push(("genre", genre.slug.clone()));
        }
        if let Some((_, value)) = STATUSES.get(status).filter(|(_, value)| !value.is_empty()) {
            params.push(("status", (*value).to_owned()));
        }
        if let Some((_, value)) = TYPES.get(kind).filter(|(_, value)| !value.is_empty()) {
            params.push(("type", (*value).to_owned()));
        }
        if page > 1 {
            params.push(("page", page.to_string()));
        }
        if !params.is_empty() {
            url.push('?');
            url.push_str(
                &params
                    .iter()
                    .map(|(key, value)| format!("{key}={}", encode_component(value)))
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        url
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/page-data/browse")))
            .await?
            .success()?;
        let data: GenresDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid genres json: {error}")))?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(data.all_genres.clone());
        }
        Ok(data.all_genres)
    }

    fn build_filters(genres: Option<&[GenreDto]>) -> Vec<Filter> {
        let mut filters = vec![select_filter("Sort", SORTS, 0)];
        if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
            let mut values = vec!["Any".to_owned()];
            values.extend(genres.iter().map(|genre| genre.name.clone()));
            filters.push(Filter::Select {
                name: "Genre".to_owned(),
                values,
                default: 0,
            });
        }
        filters.push(select_filter("Status", STATUSES, 0));
        filters.push(select_filter("Type", TYPES, 0));
        if genres.is_none() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    async fn manga_page(&self, slug: &str) -> Result<MangaPageDto, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/page-data/title/{slug}"
            )))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid manga json: {error}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str()
            != Url::parse(BASE_URL)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .as_deref()
        {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("title") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let page = self.manga_page(slug).await?;
        let mut manga = page.manga.to_smanga(&Self::base()?);
        manga.initialized = true;
        Ok(Some(manga))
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

fn select_filter(name: &str, options: &[(&str, &str)], default: usize) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(default).unwrap_or(0),
    }
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~') {
            out.push(character);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for Komix {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(Self::build_filters(None))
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
        let url = Self::browse_url(page, "", 0, None, 0, 0, None);
        self.browse(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::browse_url(page, "", 1, None, 0, 0, None);
        self.browse(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = crate::dto::http_url(query) {
            return Ok(MangasPage {
                mangas: self.get_manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let genres = self.cached_genres();
        let has_genre = genres.as_ref().is_some_and(|genres| !genres.is_empty());
        let mut sort = 0_usize;
        let mut genre = None;
        let mut status = 0_usize;
        let mut kind = 0_usize;
        let shift = i32::from(has_genre);
        for change in filters {
            let Ok(index) = usize::try_from(change.select_state.unwrap_or_default()) else {
                continue;
            };
            if change.position == 0 {
                sort = index;
            } else if change.position == 1 && has_genre {
                genre = Some(index.saturating_sub(1));
            } else if change.position == 1 + shift {
                status = index;
            } else if change.position == 2 + shift {
                kind = index;
            }
        }
        let url = Self::browse_url(
            page,
            query,
            sort,
            genre.filter(|index| has_genre && *index < genres.as_ref().map_or(0, Vec::len)),
            status,
            kind,
            genres.as_deref(),
        );
        self.browse(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let page = self.manga_page(&manga.url).await?;
        let base = Self::base()?;
        let mut updated = page.manga.to_smanga(&base);
        updated.initialized = true;
        let chapters = page
            .chapters
            .iter()
            .rev()
            .map(|chapter| chapter.to_schapter(&page.manga.slug))
            .collect();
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Url::parse(&Self::chapter_url(chapter))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let segments: Vec<&str> = chapter_url.path_segments().into_iter().flatten().collect();
        let slug = segments
            .get(1)
            .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
        let number = segments
            .get(3)
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let mut api_url = Url::parse(&format!("{BASE_URL}/api/page-data/chapter/{slug}/{number}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        api_url.set_query(chapter_url.query());
        let response = self
            .net
            .send(Request::get(api_url.as_str()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let payload: Value = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let pages = payload
            .get("chapter")
            .and_then(|chapter| chapter.get("pages"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut result = Vec::with_capacity(pages.len());
        for (index, page) in pages.iter().enumerate() {
            let Some(encoded) = page.get("enc").and_then(Value::as_str) else {
                continue;
            };
            result.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{BASE_URL}/api/images?t={}",
                    encode_component(encoded)
                )),
                music_key: None,
            });
        }
        Ok(result)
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
    fn browse_urls_follow_the_filter_order() {
        assert_eq!(
            Komix::browse_url(1, "", 0, None, 0, 0, None),
            "https://komix.to/api/page-data/browse"
        );
        assert_eq!(
            Komix::browse_url(1, "", 1, None, 0, 0, None),
            "https://komix.to/api/page-data/browse?sort=date"
        );
        assert_eq!(
            Komix::browse_url(2, " love ", 0, None, 0, 0, None),
            "https://komix.to/api/page-data/browse?q=love&page=2"
        );
        assert_eq!(
            Komix::browse_url(1, "", 5, None, 4, 2, None),
            "https://komix.to/api/page-data/browse?sort=za&status=dropped&type=manhwa"
        );
    }

    #[test]
    fn genres_are_only_added_when_loaded() {
        let genres = vec![GenreDto {
            slug: "romance".to_owned(),
            name: "Romance".to_owned(),
        }];
        assert_eq!(
            Komix::browse_url(1, "", 0, Some(0), 0, 0, Some(&genres)),
            "https://komix.to/api/page-data/browse?genre=romance"
        );
    }
}
