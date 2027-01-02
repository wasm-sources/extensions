mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    BrowseDto, CategoriesDto, CategoryDto, ChapterDto, ChapterRefDto, PageDto, SeriesDto,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 4_914_886_874_173_829_564;
const BASE_URL: &str = "https://toonkr.org";
const PAGE_SIZE: i64 = 24;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SORTS: &[(&str, &str)] = &[
    ("popular", "Populaire"),
    ("recent", "Récents"),
    ("rating", "Mieux notés"),
];

pub struct Toonkr {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    categories: Mutex<Option<Vec<CategoryDto>>>,
}

impl Toonkr {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Toonkr".to_owned(),
                lang: "fr".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Toonkr (FR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            categories: Mutex::new(None),
        }
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn browse(
        &self,
        page: i32,
        sort: &str,
        category: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/public/browse"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("sort", sort);
            if let Some(category) = category {
                pairs.append_pair("category", category);
            }
        }
        let data: BrowseDto = self.fetch_json(url.as_str()).await?;
        let mangas = data
            .items
            .iter()
            .map(|item| item.to_smanga(BASE_URL, false))
            .collect();
        let has_next_page = i64::from(page) * PAGE_SIZE < i64::from(data.total);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_categories(&self) -> Result<Vec<CategoryDto>, SourceError> {
        if let Some(cached) = self.categories.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let data: CategoriesDto = self
            .fetch_json(&format!("{BASE_URL}/api/public/categories"))
            .await?;
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(data.items.clone());
        }
        Ok(data.items)
    }

    fn build_filters(categories: Option<&[CategoryDto]>) -> Vec<Filter> {
        let mut genre_values = vec!["Tous".to_owned()];
        if let Some(categories) = categories {
            genre_values.extend(categories.iter().map(|cat| cat.name.clone()));
        }
        let mut filters = vec![
            Filter::Select {
                name: "Tri".to_owned(),
                values: SORTS.iter().map(|(_, label)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: genre_values,
                default: 0,
            },
        ];
        if categories.is_none() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    async fn selected_category(&self, state: i32) -> Result<Option<String>, SourceError> {
        if state <= 0 {
            return Ok(None);
        }
        let categories = self.load_categories().await?;
        let index = usize::try_from(state - 1).unwrap_or(usize::MAX);
        Ok(categories
            .get(index)
            .map(|cat| cat.genre.clone())
            .filter(|genre| !genre.trim().is_empty()))
    }
}

#[async_trait]
impl Source for Toonkr {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "popular", None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "recent", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/api/public/search"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("q", query);
            let data: BrowseDto = self.fetch_json(url.as_str()).await?;
            return Ok(MangasPage {
                mangas: data
                    .items
                    .iter()
                    .map(|item| item.to_smanga(BASE_URL, false))
                    .collect(),
                has_next_page: false,
            });
        }
        let sort_state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let sort = usize::try_from(sort_state)
            .ok()
            .and_then(|index| SORTS.get(index))
            .map_or("popular", |(value, _)| *value);
        let genre_state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let category = self.selected_category(genre_state).await?;
        self.browse(page, sort, category.as_deref()).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(categories) = self.categories.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(Self::build_filters(Some(&categories)));
        }
        let filters = Self::build_filters(None);
        let _preload = self.load_categories().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if details {
            let dto: SeriesDto = self
                .fetch_json(&format!("{BASE_URL}/api/public/series/{}", manga.url))
                .await?;
            dto.to_smanga(BASE_URL, true)
        } else {
            manga.clone()
        };
        let updated_chapters = if chapters_requested {
            let mut list: Vec<ChapterDto> = self
                .fetch_json(&format!(
                    "{BASE_URL}/api/public/series/{}/chapters",
                    manga.url
                ))
                .await?;
            list.reverse();
            list.iter().map(ChapterDto::to_schapter).collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}/manhwa/{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/lire/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let pages: Vec<PageDto> = self
            .fetch_json(&format!(
                "{BASE_URL}/api/public/chapters/{}/pages",
                chapter.url
            ))
            .await?;
        pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| {
                let image_url = base
                    .join(&page.url)
                    .map(String::from)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("toonkr.org") {
            return Ok(false);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        Ok(matches!(first, Some("manhwa" | "lire")) && second.is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("toonkr.org") {
            return Err(SourceError::NotFound);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        let slug = match (first, second) {
            (Some("manhwa"), Some(slug)) => slug.to_owned(),
            (Some("lire"), Some(chapter_id)) => {
                let reference: ChapterRefDto = self
                    .fetch_json(&format!("{BASE_URL}/api/public/chapters/{chapter_id}"))
                    .await?;
                reference.series_slug
            }
            _ => return Err(SourceError::NotFound),
        };
        let stub = SManga {
            url: slug,
            title: Some(String::new()),
            ..Default::default()
        };
        let updated = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: updated.manga,
            chapter: None,
        })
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
}
