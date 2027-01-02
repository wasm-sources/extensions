use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

use crate::dto::{QwikDataDto, SeriesDto, SeriesPageDto, proxied};

const PAGE_SIZE: usize = 18;
const FILTER_HEADER: &str = "Ignored by text search. Only the first one set is used.";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const BASE_URL_PREF_KEY: &str = "overrideBaseUrl";

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub(crate) struct QwikConfig {
    pub(crate) id: i64,
    pub(crate) name: &'static str,
    pub(crate) lang: &'static str,
    pub(crate) default_base_url: &'static str,
    pub(crate) configurable_base_url: bool,
    pub(crate) list_route: &'static str,
    pub(crate) types: &'static [&'static str],
    pub(crate) statuses: &'static [(&'static str, &'static str)],
    pub(crate) image_proxy: &'static str,
    pub(crate) fixed_type_route: Option<&'static str>,
}

pub struct QwikKomik {
    config: QwikConfig,
    info: SourceInfo,
    net: Net,
    _clock: Clock,
    base: RwLock<String>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl QwikKomik {
    pub(crate) fn new(config: QwikConfig, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.to_owned(),
            lang: config.lang.to_owned(),
            supports_latest: true,
            is_configurable: config.configurable_base_url,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.default_base_url.to_owned()),
            home_url: Some(config.default_base_url.to_owned()),
        };
        let default_base = config.default_base_url.to_owned();
        Self {
            config,
            info,
            net,
            _clock: clock,
            base: RwLock::new(default_base),
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.base.read().map_or_else(
            |_| self.config.default_base_url.to_owned(),
            |guard| guard.clone(),
        )
    }

    fn normalize_base(&self, raw: &str) -> String {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            self.config.default_base_url.to_owned()
        } else {
            trimmed.to_owned()
        }
    }

    fn type_route(&self, kind: &str) -> String {
        self.config
            .fixed_type_route
            .map_or_else(|| kind.to_lowercase(), str::to_owned)
    }

    async fn load_page(&self, url: &Url) -> Result<Vec<Value>, SourceError> {
        let mut q_url = url.clone();
        {
            let mut segments = q_url
                .path_segments_mut()
                .map_err(|()| SourceError::Other(format!("invalid url {url}")))?;
            segments.pop_if_empty();
            segments.push("q-data.json");
        }
        let response = self
            .net
            .send(Request::get(q_url.as_str()))
            .await?
            .success()?;
        let data: QwikDataDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("parse q-data: {error}")))?;
        data.loader_results()
    }

    async fn get_manga_list(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut page_url = url.clone();
        page_url
            .query_pairs_mut()
            .append_pair("page", &page.to_string());
        let results = self.load_page(&page_url).await?;
        if let Some(paginated_value) = results.iter().find(|item| {
            item.as_object()
                .is_some_and(|o| o.contains_key("totalPages"))
        }) {
            let paginated: SeriesPageDto = serde_json::from_value(paginated_value.clone())
                .map_err(|error| SourceError::Other(format!("parse series page: {error}")))?;
            return Ok(MangasPage {
                mangas: self.to_smanga_list(&paginated.items),
                has_next_page: page < paginated.total_pages,
            });
        }
        let mut series = Vec::new();
        for result in results {
            if let Value::Array(items) = result {
                for item in items {
                    let candidate = item.get("komik").unwrap_or(&item);
                    if candidate
                        .as_object()
                        .is_some_and(|obj| obj.contains_key("slug"))
                    {
                        let dto: SeriesDto =
                            serde_json::from_value(candidate.clone()).map_err(|error| {
                                SourceError::Other(format!("parse series: {error}"))
                            })?;
                        series.push(dto);
                    }
                }
            }
        }
        let has_next_page =
            usize::try_from(page).is_ok_and(|p| series.len() >= p.saturating_mul(PAGE_SIZE));
        Ok(MangasPage {
            mangas: self.to_smanga_list(&series),
            has_next_page,
        })
    }

    fn to_smanga_list(&self, items: &[SeriesDto]) -> Vec<SManga> {
        items
            .iter()
            .filter(|series| !series.slug.is_empty())
            .map(|series| {
                let url = format!("{}/{}", self.type_route(&series.kind), series.slug);
                let mut manga = series.to_smanga(url, self.config.image_proxy, false);
                manga.memo = series.newest_chapters();
                manga
            })
            .collect()
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let cached = self.genres.lock().await.clone();
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let base = self.base_url();
        let url = Url::parse(&format!("{base}/tax/genre"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let results = self.load_page(&url).await?;
        let mut genres = Vec::new();
        for result in results {
            if let Value::Array(items) = result {
                for item in items {
                    if let Some(obj) = item.as_object()
                        && let (Some(name), Some(slug)) = (
                            obj.get("name").and_then(Value::as_str),
                            obj.get("slug").and_then(Value::as_str),
                        )
                    {
                        genres.push((name.to_owned(), format!("tax/genre/{slug}")));
                    }
                }
            }
        }
        *self.genres.lock().await = Some(genres.clone());
        Ok(genres)
    }

    fn build_filters(&self, genres: Option<&[(String, String)]>) -> Vec<Filter> {
        let mut filters = vec![Filter::Header {
            name: FILTER_HEADER.to_owned(),
        }];
        if let Some(genres) = genres {
            let mut values = Vec::with_capacity(genres.len() + 1);
            values.push("All".to_owned());
            values.extend(genres.iter().map(|(name, _)| name.clone()));
            filters.push(Filter::Select {
                name: "Genre".to_owned(),
                values,
                default: 0,
            });
        }
        let mut type_values = Vec::with_capacity(self.config.types.len() + 1);
        type_values.push("All".to_owned());
        type_values.extend(self.config.types.iter().copied().map(str::to_owned));
        filters.push(Filter::Select {
            name: "Type".to_owned(),
            values: type_values,
            default: 0,
        });
        if !self.config.statuses.is_empty() {
            let mut status_values = Vec::with_capacity(self.config.statuses.len() + 1);
            status_values.push("All".to_owned());
            status_values.extend(
                self.config
                    .statuses
                    .iter()
                    .map(|(name, _)| (*name).to_owned()),
            );
            filters.push(Filter::Select {
                name: "Status".to_owned(),
                values: status_values,
                default: 0,
            });
        }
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

    fn build_preferences(&self) -> Vec<Preference> {
        if !self.config.configurable_base_url {
            return Vec::new();
        }
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(BASE_URL_PREF_KEY.to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.config.default_base_url.to_owned()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }]
    }

    fn selected_route(
        &self,
        filters: &[FilterChange],
        genres: &[(String, String)],
    ) -> Option<String> {
        let type_routes: Vec<String> = self
            .config
            .types
            .iter()
            .map(|t| format!("type/{}", t.to_lowercase()))
            .collect();
        let status_routes: Vec<String> = self
            .config
            .statuses
            .iter()
            .map(|(_, route)| (*route).to_owned())
            .collect();
        let mut route_groups: Vec<(i32, Vec<String>)> = Vec::new();
        route_groups.push((1, genres.iter().map(|(_, route)| route.clone()).collect()));
        route_groups.push((2, type_routes));
        if !status_routes.is_empty() {
            route_groups.push((3, status_routes));
        }
        for (pos, options) in route_groups {
            if let Some(state) = filters
                .iter()
                .find(|change| change.position == pos)
                .and_then(|change| change.select_state)
                && let Ok(index) = usize::try_from(state)
                && let Some(route) = index.checked_sub(1).and_then(|i| options.get(i))
            {
                return Some(route.clone());
            }
        }
        None
    }

    fn parse_manga_path(&self, raw_url: &str) -> Option<String> {
        let parsed = Url::parse(raw_url).ok()?;
        let base_host = Url::parse(&self.base_url()).ok()?.host_str()?.to_owned();
        if parsed.host_str()? != base_host {
            return None;
        }
        let segments: Vec<&str> = parsed.path_segments()?.collect();
        let kind = *segments.first()?;
        let slug = *segments.get(1)?;
        if slug.is_empty() || !self.config.types.iter().any(|t| self.type_route(t) == kind) {
            return None;
        }
        Some(format!("{kind}/{slug}"))
    }
}

#[async_trait]
impl Source for QwikKomik {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{}/popular", self.base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        self.get_manga_list(&url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url =
            Url::parse(&self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        self.get_manga_list(&url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.base_url();
        let url = if query.trim().is_empty() {
            let route = if filters.is_empty() {
                self.config.list_route.to_owned()
            } else {
                let genres = self.load_genres().await?;
                self.selected_route(filters, &genres)
                    .unwrap_or_else(|| self.config.list_route.to_owned())
            };
            Url::parse(&format!("{base}/{route}"))
                .map_err(|error| SourceError::Other(error.to_string()))?
        } else {
            let mut parsed =
                Url::parse(&base).map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut segments = parsed
                    .path_segments_mut()
                    .map_err(|()| SourceError::Other(format!("invalid base url {base}")))?;
                segments.pop_if_empty();
                segments.push("search");
                segments.push(query.trim());
            }
            parsed
        };
        self.get_manga_list(&url, page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.genres.lock().await.clone();
        if let Some(genres) = cached {
            return Ok(self.build_filters(Some(&genres)));
        }
        let initial = self.build_filters(None);
        let _preload = self.load_genres().await;
        Ok(initial)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if self.config.configurable_base_url && position == 0 {
            if let PrefValue::Text(raw) = value {
                let normalized = self.normalize_base(&raw);
                if let Ok(mut guard) = self.base.write() {
                    *guard = normalized;
                }
            }
            return Ok(self.build_preferences());
        }
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = format!("{}/{}/", self.base_url(), manga.url);
        let parsed =
            Url::parse(&manga_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let results = self.load_page(&parsed).await?;
        let series_value = results
            .into_iter()
            .find(|item| item.as_object().is_some_and(|o| o.contains_key("slug")))
            .ok_or_else(|| SourceError::Other("missing series in q-data".to_owned()))?;
        let series: SeriesDto = serde_json::from_value(series_value)
            .map_err(|error| SourceError::Other(format!("parse series: {error}")))?;
        let mut updated = series.to_smanga(manga.url.clone(), self.config.image_proxy, true);
        updated.memo.clone_from(&manga.memo);
        let chapters = series.to_schapters(&manga);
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
        let base = self.base_url();
        let manga_url = manga.map(|item| format!("{base}/{}/", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}/{}/", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{}/{}/", self.base_url(), chapter.url);
        let parsed =
            Url::parse(&chapter_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let results = self.load_page(&parsed).await?;
        let data = results
            .iter()
            .find_map(|item| item.as_object()?.get("data"))
            .ok_or_else(|| SourceError::Other("missing chapter data in q-data".to_owned()))?;
        let images = data
            .get("chapters")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|first| first.get("images"))
            .and_then(Value::as_object)
            .ok_or_else(|| SourceError::Other("missing chapter images in q-data".to_owned()))?;
        let mut ordered: Vec<(&String, &Value)> = images.iter().collect();
        ordered.sort_by_key(|(key, _)| (key.parse::<usize>().unwrap_or(usize::MAX), key.as_str()));
        let mut pages = Vec::with_capacity(ordered.len());
        for (idx, (_, image)) in ordered.into_iter().enumerate() {
            let src = image
                .get("src")
                .and_then(Value::as_str)
                .ok_or_else(|| SourceError::Other("missing image src".to_owned()))?;
            let index =
                i32::try_from(idx).map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(proxied(src, self.config.image_proxy)),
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
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(image)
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
        Ok(self.parse_manga_path(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let path = self.parse_manga_path(url).ok_or(SourceError::NotFound)?;
        let stub = SManga {
            url: path,
            title: Some(String::new()),
            ..SManga::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
        })
    }
}
