mod date;
mod html;
mod markdown;
mod parse_v1;
mod parse_v2;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::BTreeMap;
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

use crate::html::{doc_base_url, is_novel, parse_selector};
use crate::parse_v1::{
    parse_chapters, parse_details, parse_genres_livewire, parse_genres_v1, parse_latest,
    parse_pages_livewire, parse_pages_v1, parse_popular_v1, parse_search_livewire, parse_search_v1,
};
use crate::parse_v2::{
    AjaxSearchResponse, ChaptersResponse, V2FilterGroup, parse_ajax_search_v2, parse_chapters_v2,
    parse_details_v2, parse_filter_groups_v2, parse_latest_v2, parse_pages_v2,
};
use crate::sites::{Site, Variant};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SHOW_PAID_CHAPTERS_PREF: &str = "pref_show_paid_chap";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Manga", "manga"),
    ("Mangatoon", "mangatoon"),
    ("Comic", "comic"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Dropped", "dropped"),
    ("Hiatus", "hiatus"),
];

#[derive(Clone)]
enum FilterCache {
    Genres(BTreeMap<String, String>),
    V2Groups(Vec<V2FilterGroup>),
}

pub struct Keyoapp {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_paid_chapters: Mutex<bool>,
    filter_cache: Mutex<Option<FilterCache>>,
}

impl Keyoapp {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
            show_paid_chapters: Mutex::new(false),
            filter_cache: Mutex::new(None),
        }
    }

    fn show_paid(&self) -> bool {
        self.show_paid_chapters.lock().is_ok_and(|g| *g)
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn series_url_v2(&self, slug: &str) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build path for base url".to_owned()))?
            .push(slug);
        Ok(url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.show_paid();
        vec![Preference::SwitchPreference {
            key: Some(SHOW_PAID_CHAPTERS_PREF.to_owned()),
            title: Some("Display paid chapters".to_owned()),
            summary: Some(if current {
                "Paid chapters will appear.".to_owned()
            } else {
                "Only free chapters will be displayed.".to_owned()
            }),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    fn cached_filters(&self) -> Option<FilterCache> {
        self.filter_cache.lock().ok().and_then(|g| g.clone())
    }

    async fn load_filters(&self) -> Result<FilterCache, SourceError> {
        let cache = match self.config.variant {
            Variant::V1 => {
                let (doc, _) = self
                    .get_doc(format!("{}/series/", self.config.base_url))
                    .await?;
                FilterCache::Genres(parse_genres_v1(&doc)?)
            }
            Variant::Livewire => {
                let (doc, _) = self
                    .get_doc(format!("{}/search", self.config.base_url))
                    .await?;
                FilterCache::Genres(parse_genres_livewire(&doc)?)
            }
            Variant::V2 => {
                let mut url = self.base()?;
                url.query_pairs_mut().append_pair("browse", "1");
                let (doc, base) = self.get_doc(url.into()).await?;
                FilterCache::V2Groups(parse_filter_groups_v2(&doc, &base)?)
            }
        };
        if let Ok(mut guard) = self.filter_cache.lock() {
            *guard = Some(cache.clone());
        }
        Ok(cache)
    }

    fn v1_base_filters(genres: Option<&BTreeMap<String, String>>) -> Vec<Filter> {
        let mut list = Vec::new();
        if let Some(map) = genres
            && !map.is_empty()
        {
            list.push(Filter::Group {
                name: "Genres".to_owned(),
                filters: map
                    .keys()
                    .map(|name| Filter::CheckBox {
                        name: name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        }
        list.push(Filter::Group {
            name: "Type".to_owned(),
            filters: TYPES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        });
        list.push(Filter::Group {
            name: "Status".to_owned(),
            filters: STATUSES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        });
        list
    }

    fn v2_filters(groups: &[V2FilterGroup]) -> Vec<Filter> {
        groups
            .iter()
            .map(|group| {
                if group.param.ends_with("[]") {
                    Filter::Group {
                        name: group.name.clone(),
                        filters: group
                            .options
                            .iter()
                            .map(|(opt_name, _)| Filter::CheckBox {
                                name: opt_name.clone(),
                                default: false,
                            })
                            .collect(),
                    }
                } else {
                    Filter::Select {
                        name: group.name.clone(),
                        values: group
                            .options
                            .iter()
                            .map(|(opt_name, _)| opt_name.clone())
                            .collect(),
                        default: 0,
                    }
                }
            })
            .collect()
    }

    fn apply_v1_filters(&self, url: &mut Url, filters: &[FilterChange]) {
        let genres = match self.cached_filters() {
            Some(FilterCache::Genres(map)) if !map.is_empty() => Some(map),
            _ => None,
        };
        let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
        if let Some(map) = &genres {
            groups.push(("genre", map.values().cloned().collect()));
        }
        groups.push(("type", TYPES.iter().map(|(_, v)| (*v).to_owned()).collect()));
        groups.push((
            "status",
            STATUSES.iter().map(|(_, v)| (*v).to_owned()).collect(),
        ));

        let mut qp = url.query_pairs_mut();
        for change in filters {
            let Ok(pos) = usize::try_from(change.position) else {
                continue;
            };
            let Some((param, values)) = groups.get(pos) else {
                continue;
            };
            let Some(child) = change.group_change.as_deref() else {
                continue;
            };
            if child.check_box_state == Some(true)
                && let Ok(child_pos) = usize::try_from(child.position)
                && let Some(val) = values.get(child_pos)
            {
                qp.append_pair(param, val);
            }
        }
    }

    fn apply_v2_filters(&self, url: &mut Url, filters: &[FilterChange]) {
        let Some(FilterCache::V2Groups(groups)) = self.cached_filters() else {
            return;
        };
        let mut qp = url.query_pairs_mut();
        for change in filters {
            let Ok(pos) = usize::try_from(change.position) else {
                continue;
            };
            let Some(group) = groups.get(pos) else {
                continue;
            };
            if group.param.ends_with("[]") {
                if let Some(child) = change.group_change.as_deref()
                    && child.check_box_state == Some(true)
                    && let Ok(child_pos) = usize::try_from(child.position)
                    && let Some((_, val)) = group.options.get(child_pos)
                {
                    qp.append_pair(&group.param, val);
                }
            } else if let Some(state) = change.select_state
                && state > 0
                && let Ok(idx) = usize::try_from(state)
                && let Some((_, val)) = group.options.get(idx)
            {
                qp.append_pair(&group.param, val);
            }
        }
    }

    async fn fetch_v2_list(
        &self,
        page: i32,
        query: Option<&str>,
        filters: &[FilterChange],
        sort: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = self.base()?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("_ajax", "search");
            if let Some(q) = query
                && !q.trim().is_empty()
            {
                qp.append_pair("q", q);
            }
            if let Some(s) = sort {
                qp.append_pair("sort", s);
            }
            let offset = (page.saturating_sub(1)).saturating_mul(20);
            qp.append_pair("offset", &offset.to_string());
        }
        self.apply_v2_filters(&mut url, filters);
        let base = self.base()?;
        let data: AjaxSearchResponse = self.get_json(url.into()).await?;
        parse_ajax_search_v2(&data, &base)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        match self.config.variant {
            Variant::V1 | Variant::Livewire => {
                let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
                if segments.get(1).is_none() {
                    return Ok(None);
                }
                let (doc, doc_base) = self.get_doc(url.as_str().to_owned()).await?;
                let mut manga =
                    parse_details(&doc, &doc_base, self.config.variant == Variant::Livewire)?;
                manga.initialized = true;
                Ok(Some(manga))
            }
            Variant::V2 => self.get_manga_by_url_v2(url).await,
        }
    }

    async fn get_manga_by_url_v2(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let non_empty: Vec<&str> = url
            .path_segments()
            .map_or_default(|segs| segs.filter(|s| !s.is_empty()).collect());
        if non_empty.len() != 1 {
            return Ok(None);
        }
        let next_slug = {
            let (doc, doc_base) = self.get_doc(url.as_str().to_owned()).await?;
            let uid_sel = parse_selector("[data-series-uid]")?;
            if let Some(el) = doc.select(&uid_sel).next() {
                if is_novel(doc.root_element()) {
                    return Ok(None);
                }
                let slug = el.attr("data-series-slug").unwrap_or("");
                let series_path = self.series_url_v2(slug)?.path().to_owned();
                let mut manga = parse_details_v2(&doc, &doc_base, &series_path)?;
                manga.initialized = true;
                return Ok(Some(manga));
            }
            let side_sel = parse_selector("#sidebar-ch-list[data-series-slug]")?;
            doc.select(&side_sel)
                .next()
                .and_then(|el| el.attr("data-series-slug"))
                .map(str::to_owned)
        };
        let Some(slug) = next_slug else {
            return Ok(None);
        };
        let series_url = self.series_url_v2(&slug)?;
        let series_path = series_url.path().to_owned();
        let (series_doc, series_base) = self.get_doc(series_url.into()).await?;
        if is_novel(series_doc.root_element()) {
            return Ok(None);
        }
        let mut manga = parse_details_v2(&series_doc, &series_base, &series_path)?;
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn fetch_series_v2(
        &self,
        slug: &str,
        parse_details: bool,
    ) -> Result<(String, Option<SManga>), SourceError> {
        let series_url = self.series_url_v2(slug)?;
        let (doc, doc_base) = self.get_doc(series_url.into()).await?;
        let uid_sel = parse_selector("[data-series-uid][data-series-slug]")?;
        let resolved = doc
            .select(&uid_sel)
            .next()
            .and_then(|el| el.attr("data-series-slug"))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("Series not found, migrate the entry".to_owned()))?;
        let details = if parse_details {
            let series_path = self.series_url_v2(&resolved)?.path().to_owned();
            Some(parse_details_v2(&doc, &doc_base, &series_path)?)
        } else {
            None
        };
        Ok((resolved, details))
    }

    async fn manga_update_v2(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let raw_slug = manga
            .url
            .trim_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_owned();
        let is_v1_url = manga.url.starts_with("/series/");
        let (slug, mut updated_manga) = if is_v1_url || fetch_details {
            let (resolved, details) = self.fetch_series_v2(&raw_slug, fetch_details).await?;
            (resolved, details.unwrap_or(manga))
        } else {
            (raw_slug, manga)
        };
        updated_manga.initialized = true;

        let updated_chapters = if fetch_chapters {
            let mut api_url = self.base()?;
            api_url
                .query_pairs_mut()
                .append_pair("_chapters_html", "1")
                .append_pair("series_slug", &slug);
            let base = self.base()?;
            let data: ChaptersResponse = self.get_json(api_url.into()).await?;
            parse_chapters_v2(&data, &base, self.show_paid(), (self.now)())?
        } else {
            chapters
        };

        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Keyoapp {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        match self.config.variant {
            Variant::V1 => {
                let url = self.base()?;
                let (doc, base) = self.get_doc(url.into()).await?;
                parse_popular_v1(&doc, &base, &self.config)
            }
            Variant::Livewire => {
                let mut url = self.base()?;
                url.set_path("/search");
                url.query_pairs_mut()
                    .append_pair("sort", "popular")
                    .append_pair("page", &page.to_string());
                let (doc, base) = self.get_doc(url.into()).await?;
                parse_search_livewire(&doc, &base)
            }
            Variant::V2 => self.fetch_v2_list(page, None, &[], Some("popular")).await,
        }
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        match self.config.variant {
            Variant::V1 => {
                let (doc, base) = self
                    .get_doc(format!("{}/latest/", self.config.base_url))
                    .await?;
                parse_latest(&doc, &base, false)
            }
            Variant::Livewire => {
                let (doc, base) = self
                    .get_doc(format!("{}/latest?page={page}", self.config.base_url))
                    .await?;
                parse_latest(&doc, &base, true)
            }
            Variant::V2 => {
                let mut url = self.base()?;
                url.query_pairs_mut()
                    .append_pair("_ajax", "recent-chapters")
                    .append_pair("page", &page.to_string());
                let (doc, base) = self.get_doc(url.into()).await?;
                parse_latest_v2(&doc, &base)
            }
        }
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
        match self.config.variant {
            Variant::V1 => {
                let mut url = self.base()?;
                url.set_path("/series");
                if !query.trim().is_empty() {
                    url.query_pairs_mut().append_pair("q", query);
                }
                self.apply_v1_filters(&mut url, filters);
                let (doc, base) = self.get_doc(url.as_str().to_owned()).await?;
                parse_search_v1(&doc, &base, &url)
            }
            Variant::Livewire => {
                let mut url = self.base()?;
                url.set_path("/search");
                {
                    let mut qp = url.query_pairs_mut();
                    if page > 1 {
                        qp.append_pair("page", &page.to_string());
                    }
                    if !query.trim().is_empty() {
                        let truncated: String = query.chars().take(100).collect();
                        qp.append_pair("title", &truncated);
                    }
                }
                self.apply_v1_filters(&mut url, filters);
                let (doc, base) = self.get_doc(url.into()).await?;
                parse_search_livewire(&doc, &base)
            }
            Variant::V2 => self.fetch_v2_list(page, Some(query), filters, None).await,
        }
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(cache) = self.cached_filters() {
            return Ok(match cache {
                FilterCache::Genres(map) => Self::v1_base_filters(Some(&map)),
                FilterCache::V2Groups(groups) => Self::v2_filters(&groups),
            });
        }
        let _preload = self.load_filters().await;
        let mut list = match self.config.variant {
            Variant::V1 | Variant::Livewire => Self::v1_base_filters(None),
            Variant::V2 => Vec::new(),
        };
        if !list.is_empty() {
            list.push(Filter::Separator {
                name: String::new(),
            });
        }
        list.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(list)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if self.config.variant == Variant::V2 {
            return self
                .manga_update_v2(manga, chapters, fetch_details, fetch_chapters)
                .await;
        }
        let is_livewire = self.config.variant == Variant::Livewire;
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base, is_livewire)?;
        details.initialized = true;
        let chapter_list =
            parse_chapters(&doc, &base, is_livewire, self.show_paid(), (self.now)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters.iter().map(|c| Some(self.chapter_url(c))).collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        match self.config.variant {
            Variant::V1 => parse_pages_v1(&doc, &base),
            Variant::Livewire => parse_pages_livewire(&doc),
            Variant::V2 => parse_pages_v2(&doc, &base),
        }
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

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.show_paid_chapters.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn preferences_toggle_show_paid_chapters() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Keyoapp::new(sites::site("erisscans").unwrap(), net, clock);
        let initial = source.preferences().await?;
        assert!(matches!(
            initial.as_slice(),
            [Preference::SwitchPreference {
                current_value: Some(false),
                ..
            }]
        ));
        let updated = source.set_preference(0, PrefValue::Bool(true)).await?;
        assert!(matches!(
            updated.as_slice(),
            [Preference::SwitchPreference {
                current_value: Some(true),
                ..
            }]
        ));
        Ok(())
    }

    #[tokio::test]
    async fn v2_filters_show_hint_without_separator_when_unloaded() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Keyoapp::new(sites::site("asmotoon").unwrap(), net, clock);
        let filters = source.filters().await?;
        assert!(matches!(
            filters.as_slice(),
            [Filter::Header { name }] if name == FILTER_HINT
        ));
        Ok(())
    }
}
