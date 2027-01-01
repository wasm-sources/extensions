#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod rsc;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{CatalogDto, ChapterPagesDto, PopularDto, SeriesDto, SeriesListDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nexcomic.com";
const SOURCE_ID: i64 = 3_024_771_939_240_549_070;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: &[(&str, &str)] = &[("Most Viewed", "viewed"), ("Newest", "newest")];
const TYPES: &[&str] = &[
    "Manga",
    "Manhwa",
    "Manhua",
    "Webtoon",
    "Novel",
    "Doujinshi",
    "Other",
];
const STATUSES: &[&str] = &["Ongoing", "Completed"];

pub struct NexComic {
    info: SourceInfo,
    net: Net,
}

impl NexComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "NexComic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("NexComic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_all_series(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let list: SeriesListDto = self
            .get_json(format!("{BASE_URL}/api/local/series"))
            .await?;
        Ok(list.data)
    }

    async fn get_popular_ranking(&self) -> Result<HashMap<String, usize>, SourceError> {
        let popular: PopularDto = self
            .get_json(format!("{BASE_URL}/api/local/popular?limit=100&period=all"))
            .await?;
        Ok(popular
            .data
            .into_iter()
            .enumerate()
            .map(|(index, entry)| (entry.slug, index))
            .collect())
    }

    async fn get_catalog(&self, slug: &str) -> Result<CatalogDto, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/series/{slug}.rsc")))
            .await?
            .success()?;
        rsc::extract(&response.text(), &|value| {
            value.is_object() && value.get("series").is_some() && value.get("chapters").is_some()
        })
    }

    async fn get_search_page(
        &self,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(filters);
        let ranking = if sort_uri(state.sort) == "viewed" {
            Some(self.get_popular_ranking().await?)
        } else {
            None
        };
        let types = checked_names(TYPES, &state.types);
        let statuses = checked_names(STATUSES, &state.statuses);
        let needle = query.trim().to_lowercase();
        let series = self.get_all_series().await?;
        let mut matching: Vec<&SeriesDto> = series
            .iter()
            .filter(|series| {
                std::iter::once(&series.title)
                    .chain(series.alternative_titles.iter())
                    .any(|title| title.to_lowercase().contains(&needle))
                    && (types.is_empty() || series.kind_is(&types))
                    && (statuses.is_empty() || series.status_is(&statuses))
            })
            .collect();
        if let Some(ranking) = ranking {
            matching.sort_by_key(|series| ranking.get(&series.slug).copied().unwrap_or(usize::MAX));
        }
        Ok(MangasPage {
            mangas: matching
                .into_iter()
                .map(|series| series.to_smanga(BASE_URL, false))
                .collect(),
            has_next_page: false,
        })
    }
}

fn sort_uri(index: usize) -> &'static str {
    SORTS.get(index).map_or("viewed", |(_, uri)| *uri)
}

fn checked_names(options: &[&str], flags: &[bool]) -> Vec<String> {
    options
        .iter()
        .zip(flags)
        .filter(|(_, on)| **on)
        .map(|(name, _)| (*name).to_owned())
        .collect()
}

struct SearchState {
    sort: usize,
    types: Vec<bool>,
    statuses: Vec<bool>,
}

impl SearchState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: 0,
            types: vec![false; TYPES.len()],
            statuses: vec![false; STATUSES.len()],
        };
        for change in changes {
            match change.position {
                0 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                        state.sort = index;
                    }
                }
                1 => {
                    if let Some(inner) = change.group_change.as_deref() {
                        apply_bool(&mut state.types, inner);
                    }
                }
                2 => {
                    if let Some(inner) = change.group_change.as_deref() {
                        apply_bool(&mut state.statuses, inner);
                    }
                }
                _ => {}
            }
        }
        state
    }
}

fn apply_bool(flags: &mut [bool], change: &FilterChange) {
    if let Some(on) = change.check_box_state
        && let Ok(position) = usize::try_from(change.position)
        && let Some(slot) = flags.get_mut(position)
    {
        *slot = on;
    }
}

fn manga_slug(url: &str) -> &str {
    let trimmed = url.trim_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn chapter_slug(chapter: &SChapter) -> (&str, &str) {
    let mut parts = chapter.url.split('/');
    let series = parts.next().unwrap_or_default();
    let slug = parts.next().unwrap_or_default();
    (series, slug)
}

fn chapter_url(chapter: &SChapter) -> String {
    let (series, slug) = chapter_slug(chapter);
    format!("{BASE_URL}/series/{series}/chapter/{slug}")
}

#[async_trait]
impl Source for NexComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Group {
                name: "Types".to_owned(),
                filters: TYPES
                    .iter()
                    .map(|name| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Group {
                name: "Status".to_owned(),
                filters: STATUSES
                    .iter()
                    .map(|name| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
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
        self.get_search_page("", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let series = self.get_all_series().await?;
        Ok(MangasPage {
            mangas: series
                .iter()
                .map(|series| series.to_smanga(BASE_URL, false))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_search_page(query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga.url).to_owned();
        let catalog = self.get_catalog(&slug).await?;
        let series = catalog
            .series
            .iter()
            .find(|series| series.slug == slug)
            .ok_or_else(|| SourceError::Other(format!("No series with slug {slug}")))?;
        let mut chapters: Vec<SChapter> = catalog
            .chapters
            .iter()
            .filter(|chapter| chapter.series_slug == slug && !chapter.locked)
            .map(crate::dto::ChapterDto::to_schapter)
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(MangaUpdate {
            manga: series.to_smanga(BASE_URL, true),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/series/{}", manga_slug(&manga.url))),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{}.rsc", chapter_url(chapter))))
            .await?
            .success()?;
        let pages: ChapterPagesDto = rsc::extract(&response.text(), &|value| {
            value.is_object()
                && value.get("chapterNumber").is_some()
                && value
                    .get("pages")
                    .and_then(Value::as_array)
                    .is_some_and(|pages| !pages.is_empty())
        })?;
        let mut pages = pages.pages;
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{}", page.url)),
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
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_taken_from_the_last_url_segment() {
        assert_eq!(
            manga_slug("reincarnated-as-someone"),
            "reincarnated-as-someone"
        );
        assert_eq!(manga_slug("/manga/some-slug/"), "some-slug");
        assert_eq!(manga_slug(""), "");
    }

    #[test]
    fn chapter_urls_rebuild_the_series_and_chapter_path() {
        let chapter = SChapter {
            url: "some-slug/chapter-12".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter),
            "https://nexcomic.com/series/some-slug/chapter/chapter-12"
        );
    }

    #[test]
    fn the_first_sort_option_is_the_default_view_count_order() {
        assert_eq!(sort_uri(0), "viewed");
        assert_eq!(sort_uri(1), "newest");
        assert_eq!(sort_uri(99), "viewed");
    }

    #[test]
    fn checked_names_follow_the_filter_options() {
        assert_eq!(
            checked_names(STATUSES, &[false, false]),
            Vec::<String>::new()
        );
        assert_eq!(
            checked_names(STATUSES, &[false, true]),
            vec!["Completed".to_owned()]
        );
        assert_eq!(
            checked_names(TYPES, &[true, false, false, false, false, false, true]),
            vec!["Manga".to_owned(), "Other".to_owned()]
        );
    }

    #[test]
    fn an_empty_change_list_keeps_every_group_unchecked() {
        let state = SearchState::from_changes(&[]);
        assert_eq!(state.sort, 0);
        assert!(state.types.iter().all(|on| !on));
        assert!(state.statuses.iter().all(|on| !on));
    }
}
