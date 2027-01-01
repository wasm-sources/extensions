mod dto;
mod filters;
mod html;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterListDto, PageListDto, SeriesDto, SeriesListDto};
use crate::filters::{SORT_OPTIONS, STATUS_OPTIONS, TYPE_OPTIONS, build_filters, genre_entries};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SHOW_LOCKED_CHAPTER_PREF_KEY: &str = "pref_show_locked_chapters";
const ACCEPT_JSON: &str = "application/json, text/plain, */*";

pub struct EzManhwa {
    config: Site,
    info: SourceInfo,
    net: Net,
    show_locked_chapters: Mutex<bool>,
}

impl EzManhwa {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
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
            show_locked_chapters: Mutex::new(false),
        }
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn show_locked(&self) -> bool {
        self.show_locked_chapters.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.show_locked();
        vec![Preference::SwitchPreference {
            key: Some(SHOW_LOCKED_CHAPTER_PREF_KEY.to_owned()),
            title: Some("Show locked chapters".to_owned()),
            summary: Some(
                "Show chapters requiring coins. Note: They only load if owned/logged in via webview."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/series/{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!(
            "{}/{}",
            self.config.base_url,
            chapter.url.replace("/chapters/", "/")
        )
    }

    fn page_list_url(&self, chapter: &SChapter) -> String {
        if self.has_quirk(Quirk::LegacyPageListUrl) && !chapter.url.contains("/chapters/") {
            let path = chapter.url.strip_prefix("/series/").unwrap_or(&chapter.url);
            if let Some(slash) = path.find('/') {
                return format!(
                    "{}/series/{}/chapters/{}",
                    self.config.api_url,
                    &path[..slash],
                    &path[slash + 1..]
                );
            }
        }
        format!("{}/{}", self.config.api_url, chapter.url)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let req = Request::get(url).header("Accept", ACCEPT_JSON);
        let response = self.net.send(req).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("failed to parse JSON: {error}")))
    }

    async fn fetch_series_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let dto: SeriesListDto = self.get_json(url).await?;
        let mangas = dto
            .data
            .iter()
            .filter(|series| series.series_type.as_deref() != Some("NOVEL"))
            .map(SeriesDto::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: dto.current_page < dto.total_pages,
        })
    }

    fn search_manga_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let is_search = !query.trim().is_empty();
        let endpoint = if is_search {
            format!("{}/series/search", self.config.api_url)
        } else {
            format!("{}/series", self.config.api_url)
        };
        let mut url = Url::parse(&endpoint)
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("perPage", "20");
            if is_search {
                pairs.append_pair("q", query);
            } else {
                let sort_idx = select_state(filters, 0);
                let sort_val = SORT_OPTIONS.get(sort_idx).map_or("latest", |(_, val)| *val);
                pairs.append_pair("sort", sort_val);

                let status_idx = select_state(filters, 1);
                if let Some((_, val)) = STATUS_OPTIONS.get(status_idx)
                    && !val.trim().is_empty()
                {
                    pairs.append_pair("status", val);
                }

                let type_idx = select_state(filters, 2);
                if let Some((_, val)) = TYPE_OPTIONS.get(type_idx)
                    && !val.trim().is_empty()
                {
                    pairs.append_pair("type", val);
                }

                if let Some(genres) = genre_entries(&self.config.quirks) {
                    let genre_idx = select_state(filters, 3);
                    if let Some((_, val)) = genres.get(genre_idx)
                        && !val.trim().is_empty()
                    {
                        pairs.append_pair("genre", val);
                    }
                }
            }
        }
        Ok(url)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if url.host_str() != base.host_str() || segments.first().copied() != Some("series") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied() else {
            return Ok(None);
        };
        let dto: SeriesDto = self
            .get_json(format!("{}/series/{slug}", self.config.api_url))
            .await?;
        Ok(Some(dto.to_smanga()))
    }

    async fn fetch_chapter_list(&self, series_slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let initial_url = format!(
            "{}/series/{series_slug}/chapters?page=1&perPage=100&sort=desc",
            self.config.api_url
        );
        let initial: ChapterListDto = self.get_json(initial_url).await?;
        let show_locked = self.show_locked();
        let mut chapters = Vec::new();
        for chapter in &initial.data {
            if chapter.requires_purchase != Some(true) || show_locked {
                chapters.push(chapter.to_schapter(series_slug));
            }
        }
        let mut curr = initial.current_page;
        while curr < initial.total_pages {
            curr += 1;
            let next_url = format!(
                "{}/series/{series_slug}/chapters?perPage=100&sort=desc&page={curr}",
                self.config.api_url
            );
            let page_dto: ChapterListDto = self.get_json(next_url).await?;
            for chapter in &page_dto.data {
                if chapter.requires_purchase != Some(true) || show_locked {
                    chapters.push(chapter.to_schapter(series_slug));
                }
            }
        }
        Ok(chapters)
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

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for EzManhwa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/series?page={page}&perPage=20&sort=popular",
            self.config.api_url
        );
        self.fetch_series_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/series?page={page}&perPage=20&sort=latest",
            self.config.api_url
        );
        self.fetch_series_list(url).await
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
        let url = self.search_manga_url(page, query, filters)?;
        self.fetch_series_list(url.into()).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.config.quirks))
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
            && let Ok(mut guard) = self.show_locked_chapters.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_slug = manga.url.clone();
        let mut details = if fetch_details {
            let dto: SeriesDto = self
                .get_json(format!("{}/series/{}", self.config.api_url, manga.url))
                .await?;
            dto.to_smanga()
        } else {
            manga
        };
        details.initialized = true;
        let chapter_list = if fetch_chapters {
            self.fetch_chapter_list(&series_slug).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data: PageListDto = self.get_json(self.page_list_url(chapter)).await?;
        if data.requires_purchase == Some(true) {
            let total = data
                .total_images
                .map_or_else(|| "null".to_owned(), |n| n.to_string());
            return Err(SourceError::Other(format!(
                "Chapter requires purchase ({total} pages). Log in via webview and purchase to read."
            )));
        }
        let images = data.images.ok_or_else(|| {
            SourceError::Other(
                "No images found. Chapter may be locked or require login via webview.".to_owned(),
            )
        })?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(img.url),
                music_key: None,
            })
            .collect())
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_source(stem: &str) -> EzManhwa {
        EzManhwa::new(
            sites::site(stem).unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
    }

    #[test]
    fn builds_search_and_browse_urls() -> Result<(), SourceError> {
        let ezmanga = test_source("ezmanga");
        assert_eq!(
            ezmanga.search_manga_url(2, "solo", &[])?.as_str(),
            "https://vapi.ezmanga.org/api/v1/series/search?page=2&perPage=20&q=solo"
        );
        assert_eq!(
            ezmanga
                .search_manga_url(
                    1,
                    "",
                    &[
                        FilterChange {
                            position: 0,
                            select_state: Some(1),
                            ..FilterChange::default()
                        },
                        FilterChange {
                            position: 3,
                            select_state: Some(2),
                            ..FilterChange::default()
                        },
                    ]
                )?
                .as_str(),
            "https://vapi.ezmanga.org/api/v1/series?page=1&perPage=20&sort=popular&genre=action"
        );
        Ok(())
    }

    #[test]
    fn resolves_legacy_and_unified_page_list_urls() {
        let ezmanga = test_source("ezmanga");
        let unified = SChapter {
            url: "series/foo/chapters/ch-1".to_owned(),
            ..SChapter::default()
        };
        let legacy = SChapter {
            url: "/series/foo/ch-1".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            ezmanga.page_list_url(&unified),
            "https://vapi.ezmanga.org/api/v1/series/foo/chapters/ch-1"
        );
        assert_eq!(
            ezmanga.page_list_url(&legacy),
            "https://vapi.ezmanga.org/api/v1/series/foo/chapters/ch-1"
        );
    }

    #[tokio::test]
    async fn toggles_locked_chapters_preference() -> Result<(), SourceError> {
        let qiscans = test_source("qiscans");
        assert!(!qiscans.show_locked());
        let updated = qiscans.set_preference(0, PrefValue::Bool(true)).await?;
        assert!(qiscans.show_locked());
        assert_eq!(updated.len(), 1);
        Ok(())
    }
}
