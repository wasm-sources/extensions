use std::sync::Arc;

mod dto;
mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use ext_common::Net;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, Request,
    SChapter, SManga, Source, SourceError, SourceInfo,
};
use tokio::sync::Mutex;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Comic, MetadataDto, PageListDto, SeriesDto};

const BASE_URL: &str = "https://cyrisia.com";
const SOURCE_ID: i64 = 6_453_616_087_790_682_125;
const PAGE_SIZE: usize = 100;
const LIBRARY_PATH: &str = "/api/bookshelf";

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct Cyrisia {
    info: SourceInfo,
    net: Net,
    _clock: Clock,
    catalogue: Mutex<Option<Vec<Comic>>>,
    genres: Mutex<Option<Vec<String>>>,
}

impl Cyrisia {
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Cyrisia".to_owned(),
                lang: "en".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Cyrisia (EN)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _clock: clock,
            catalogue: Mutex::new(None),
            genres: Mutex::new(None),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body).map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn get_catalogue(&self) -> Result<Vec<Comic>, SourceError> {
        let mut guard = self.catalogue.lock().await;
        if let Some(cached) = guard.as_ref() {
            let out = cached.clone();
            drop(guard);
            return Ok(out);
        }
        let series_list: Vec<SeriesDto> =
            self.get_json(&format!("{BASE_URL}{LIBRARY_PATH}")).await?;
        let metadata: HashMap<String, MetadataDto> = self
            .get_json(&format!("{BASE_URL}/api/metadata-all"))
            .await?;
        let comics: Vec<Comic> = series_list
            .into_iter()
            .filter(SeriesDto::is_comic)
            .enumerate()
            .filter_map(|(index, series)| {
                let meta = metadata.get(&series.name)?;
                if meta.is_left_out() {
                    return None;
                }
                Some(Comic::new(index, series, meta.clone()))
            })
            .collect();
        *guard = Some(comics.clone());
        drop(guard);
        Ok(comics)
    }

    async fn require_available(&self, name: &str) -> Result<MetadataDto, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/metadata"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut().append_pair("series", name);
        if let Some(q) = url.query().map(|q| q.replace('+', "%20")) {
            url.set_query(Some(&q));
        }
        let metadata: MetadataDto = self.get_json(url.as_str()).await?;
        if metadata.is_left_out() {
            return Err(SourceError::Other(
                "This series is not available".to_owned(),
            ));
        }
        Ok(metadata)
    }

    fn manga_url(name: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/series"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(name);
        Ok(url.to_string())
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let series = chapter
            .memo
            .get("series")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let mut url = Url::parse(&format!("{BASE_URL}/read"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(series)
            .push(&chapter.url);
        Ok(url.to_string())
    }

    async fn search_with_default(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        default_sort: i32,
    ) -> Result<MangasPage, SourceError> {
        let comics = self.get_catalogue().await?;
        let genres = self.genres.lock().await.clone();
        let filtered =
            filters::apply_and_sort(comics, query, filters, genres.as_deref(), default_sort);
        let page_usize = usize::try_from(page.max(1)).unwrap_or(1);
        let start = (page_usize - 1).saturating_mul(PAGE_SIZE);
        let has_next_page = page_usize.saturating_mul(PAGE_SIZE) < filtered.len();
        let mangas = filtered
            .into_iter()
            .skip(start)
            .take(PAGE_SIZE)
            .map(|comic| comic.series.to_smanga(BASE_URL))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn by_url(&self, raw: &str) -> Result<MangasPage, SourceError> {
        let Ok(url) = Url::parse(raw) else {
            return Ok(MangasPage::default());
        };
        if url.host_str() != Some("cyrisia.com") {
            return Ok(MangasPage::default());
        }
        let segments: Vec<_> = url.path_segments().map_or_default(Iterator::collect);
        if !matches!(segments.first().copied(), Some("series" | "read")) {
            return Ok(MangasPage::default());
        }
        let Some(name_seg) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(MangasPage::default());
        };
        let name = parse::percent_decode_segment(name_seg);
        let update = self
            .manga_update(
                SManga {
                    url: name,
                    ..Default::default()
                },
                Vec::new(),
                true,
                false,
            )
            .await?;
        Ok(MangasPage {
            mangas: vec![update.manga],
            has_next_page: false,
        })
    }

    pub async fn related_mangas(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let url = Self::manga_url(&manga.url)?;
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let loc = Url::parse(&response.url).map_err(|err| SourceError::Other(err.to_string()))?;
        let name = loc
            .path_segments()
            .and_then(|mut s| s.nth(1))
            .map_or_else(|| manga.url.clone(), parse::percent_decode_segment);
        let _ = self.require_available(&name).await?;
        let names = parse::parse_related_names(&response.text(), &loc);
        let catalogue: HashMap<String, SeriesDto> = self
            .get_catalogue()
            .await?
            .into_iter()
            .map(|c| (c.series.name.clone(), c.series))
            .collect();
        Ok(names
            .into_iter()
            .filter_map(|rel| catalogue.get(&rel).map(|s| s.to_smanga(BASE_URL)))
            .collect())
    }

    pub async fn fetch_genres(&self) -> Result<Vec<String>, SourceError> {
        let comics = self.get_catalogue().await?;
        let mut seen = HashSet::new();
        let mut genres: Vec<String> = comics
            .iter()
            .flat_map(|c| c.genres().iter())
            .filter(|g| seen.insert(g.to_lowercase()))
            .cloned()
            .collect();
        genres.sort_by_key(|g| g.to_lowercase());
        *self.genres.lock().await = Some(genres.clone());
        Ok(genres)
    }
}

#[async_trait]
impl Source for Cyrisia {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_default(page, "", &[], filters::POPULAR_SORT)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_default(page, "", &[], filters::LATEST_SORT)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(raw) = query.strip_prefix("url:") {
            return self.by_url(raw).await;
        }
        self.search_with_default(page, query, filters, filters::POPULAR_SORT)
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.genres.lock().await.clone();
        Ok(filters::filter_list(genres.as_deref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::manga_url(&manga.url)?;
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let html = response.text();
        if !parse::is_comic_page(&html) {
            return Err(SourceError::Other("Novels are not supported".to_owned()));
        }
        let loc = Url::parse(&response.url).map_err(|err| SourceError::Other(err.to_string()))?;
        let name = loc
            .path_segments()
            .and_then(|mut s| s.nth(1))
            .map(parse::percent_decode_segment)
            .ok_or_else(|| SourceError::Other("missing series name".to_owned()))?;
        let metadata = self.require_available(&name).await?;
        let details = parse::parse_details(&html, &loc, &name, &metadata);
        let updated_chapters = if fetch_chapters {
            parse::parse_chapters(&html, &name)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| Self::manga_url(&m.url)).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|ch| Self::chapter_url(ch).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let name = chapter
            .memo
            .get("series")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let _ = self.require_available(name).await?;
        let mut url = Url::parse(&format!("{BASE_URL}/api/comic/pages"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut()
            .append_pair("series", name)
            .append_pair("v", &chapter.url);
        if let Some(q) = url.query().map(|q| q.replace('+', "%20")) {
            url.set_query(Some(&q));
        }
        let referer = Self::chapter_url(chapter)?;
        let response = self
            .net
            .send(Request::get(url.as_str()).header("Referer", referer))
            .await?;
        let dto: PageListDto = serde_json::from_slice(&response.body)
            .map_err(|err| SourceError::Other(err.to_string()))?;
        if let Some(err) = dto.error {
            return Err(SourceError::Other(format!(
                "The site could not load this chapter, try again later ({err})"
            )));
        }
        Ok(dto
            .urls
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
