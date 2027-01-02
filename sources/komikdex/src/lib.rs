mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{DataDto, MANGA_ID, MangaDto, MangaListDto, NameDto, PagesDto, RankedMangaDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 6_962_341_117_713_900_367;
const BASE_URL: &str = "https://komikdex.net";
const API_URL: &str = "https://komikdex.net/api";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: &[(&str, &str)] = &[
    ("Terbaru diupdate", "updatedAt"),
    ("Rating", "rating"),
    ("Judul", "title"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "ONGOING"),
    ("Completed", "COMPLETED"),
    ("Hiatus", "HIATUS"),
    ("Cancelled", "CANCELLED"),
];

pub struct KomikDex {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    genres: Mutex<Option<Vec<String>>>,
}

impl KomikDex {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KomikDex".to_owned(),
                lang: "id".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "KomikDex (ID)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            genres: Mutex::new(None),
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

    async fn load_genres(&self) -> Result<Vec<String>, SourceError> {
        if let Some(cached) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let data: DataDto<Vec<NameDto>> =
            self.fetch_json(&format!("{API_URL}/manga/genres")).await?;
        let genres: Vec<String> = data.data.into_iter().map(|item| item.name).collect();
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn build_filters(genres: Option<&[String]>) -> Vec<Filter> {
        let mut status_values = vec!["Semua".to_owned()];
        status_values.extend(STATUSES.iter().map(|(label, _)| (*label).to_owned()));
        let mut filters = vec![
            Filter::Sort {
                name: "Urutkan".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: status_values,
                default: 0,
            },
        ];
        if let Some(genres) = genres {
            let mut values = vec!["Semua".to_owned()];
            values.extend(genres.iter().cloned());
            filters.push(Filter::Select {
                name: "Genre".to_owned(),
                values,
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

    async fn selected_genre(&self, state: i32) -> Result<Option<String>, SourceError> {
        if state <= 0 {
            return Ok(None);
        }
        let genres = self.load_genres().await?;
        let index = usize::try_from(state - 1).unwrap_or(usize::MAX);
        Ok(genres.get(index).cloned())
    }
}

#[async_trait]
impl Source for KomikDex {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let data: DataDto<Vec<RankedMangaDto>> = self
            .fetch_json(&format!("{API_URL}/manga/popular?limit=100"))
            .await?;
        Ok(MangasPage {
            mangas: data
                .data
                .into_iter()
                .map(|item| item.manga.to_smanga(false))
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
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state)
            .unwrap_or(SortSelection {
                index: 0,
                ascending: false,
            });
        let sort_by = usize::try_from(sort.index)
            .ok()
            .and_then(|index| SORTS.get(index))
            .map_or("updatedAt", |(_, value)| *value);
        let sort_order = if sort.ascending { "asc" } else { "desc" };
        let status = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .filter(|state| *state > 0)
            .and_then(|state| usize::try_from(state - 1).ok())
            .and_then(|index| STATUSES.get(index))
            .map(|(_, value)| *value);
        let genre_state = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let genre = self.selected_genre(genre_state).await?;

        let mut url = Url::parse(&format!("{API_URL}/manga"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("limit", "24");
            if !query.trim().is_empty() {
                pairs.append_pair("search", query.trim());
            }
            pairs.append_pair("sortBy", sort_by);
            pairs.append_pair("sortOrder", sort_order);
            if let Some(status) = status {
                pairs.append_pair("status", status);
            }
            if let Some(genre) = genre.as_deref() {
                pairs.append_pair("genre", genre);
            }
        }
        let data: DataDto<MangaListDto> = self.fetch_json(url.as_str()).await?;
        Ok(data.data.to_mangas_page())
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let filters = Self::build_filters(None);
        let _preload = self.load_genres().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data: DataDto<MangaDto> = self
            .fetch_json(&format!("{API_URL}/manga/{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: data.data.to_smanga(true),
            chapters: data.data.to_schapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}/manga/{}", item.url)),
            chapters
                .iter()
                .map(|chapter| {
                    let manga_id = chapter
                        .memo
                        .get(MANGA_ID)
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    Some(format!("{BASE_URL}/manga/{manga_id}/{}", chapter.url))
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data: DataDto<PagesDto> = self
            .fetch_json(&format!("{API_URL}/chapters/{}", chapter.url))
            .await?;
        Ok(data.data.to_page_list())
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
        if parsed.host_str() != Some("komikdex.net") {
            return Ok(false);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        Ok(first == Some("manga") && second.is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("komikdex.net") {
            return Err(SourceError::NotFound);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        let (Some("manga"), Some(id)) = (first, second) else {
            return Err(SourceError::NotFound);
        };
        let stub = SManga {
            url: id.to_owned(),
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
