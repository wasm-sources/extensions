#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod ordered;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::Serie;
use crate::ordered::OrderedMap;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://teamscanr.fr";
const CDN_URL: &str = "https://cdn.teamscanr.fr";
const IMG_PROXY_URL: &str = "https://img.teamscanr.fr";
const CUBARI_URL: &str = "https://cubari.moe";
const SOURCE_ID: i64 = 5_710_047_468_564_158_686;

const TYPE_OPTIONS: &[(&str, &str)] = &[("OS", "os"), ("Séries", "series")];
const STATUS_OPTIONS: &[(&str, &str)] = &[("Terminé", "completed"), ("En cours", "ongoing")];
const ADULT_OPTIONS: &[(&str, &str)] = &[("+18", "18"), ("Normal", "normal")];

pub struct ScanR {
    info: SourceInfo,
    net: Net,
    series_cache: Mutex<HashMap<String, Serie>>,
}

impl ScanR {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ScanR".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ScanR ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            series_cache: Mutex::new(HashMap::new()),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_index(&self) -> Result<Vec<(String, String)>, SourceError> {
        let index: OrderedMap<String> = self.get_json(format!("{CDN_URL}/index.json")).await?;
        Ok(index.into_entries())
    }

    async fn fetch_serie(&self, filename: &str) -> Result<Serie, SourceError> {
        if let Ok(cache) = self.series_cache.lock()
            && let Some(serie) = cache.get(filename)
        {
            return Ok(serie.clone());
        }
        let serie: Serie = self.get_json(format!("{CDN_URL}/{filename}")).await?;
        if let Ok(mut cache) = self.series_cache.lock() {
            cache.insert(filename.to_owned(), serie.clone());
        }
        Ok(serie)
    }
}

struct GroupState {
    flags: Vec<bool>,
}

impl GroupState {
    fn from_changes(options: &[(&str, &str)], changes: &[FilterChange], position: i32) -> Self {
        let mut flags = vec![true; options.len()];
        for change in changes.iter().filter(|change| change.position == position) {
            if let Some(inner) = change.group_change.as_deref()
                && let Some(on) = inner.check_box_state
                && let Ok(index) = usize::try_from(inner.position)
                && let Some(slot) = flags.get_mut(index)
            {
                *slot = on;
            }
        }
        Self { flags }
    }

    fn parameter(&self, options: &[(&str, &str)]) -> String {
        let selected: Vec<&str> = options
            .iter()
            .zip(&self.flags)
            .filter(|(_, on)| **on)
            .map(|((_, value), _)| *value)
            .collect();
        if selected.is_empty() {
            "all".to_owned()
        } else {
            selected.join(",")
        }
    }
}

fn group_filters(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: true,
            })
            .collect(),
    }
}

fn matches_filters(
    serie: &Serie,
    details_status: i32,
    types: &str,
    statuses: &str,
    adult: &str,
) -> bool {
    let kind = (serie.os && types.contains("os"))
        || (!serie.os && types.contains("series"))
        || types.contains("all");
    let state = (details_status == 1 && statuses.contains("ongoing"))
        || (details_status == 2 && statuses.contains("completed"))
        || statuses.contains("all");
    let mature = (serie.konami && adult.contains("18"))
        || (!serie.konami && adult.contains("normal"))
        || adult.contains("all");
    kind && state && mature
}

#[async_trait]
impl Source for ScanR {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            group_filters("Type", TYPE_OPTIONS),
            group_filters("Status", STATUS_OPTIONS),
            group_filters("Adulte ?", ADULT_OPTIONS),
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let types = GroupState::from_changes(TYPE_OPTIONS, filters, 0).parameter(TYPE_OPTIONS);
        let statuses =
            GroupState::from_changes(STATUS_OPTIONS, filters, 1).parameter(STATUS_OPTIONS);
        let adult = GroupState::from_changes(ADULT_OPTIONS, filters, 2).parameter(ADULT_OPTIONS);

        let mut mangas = Vec::new();
        for (_, filename) in self.fetch_index().await? {
            let serie = self.fetch_serie(&filename).await?;
            if query.trim().is_empty() || serie.title.to_lowercase().contains(&query.to_lowercase())
            {
                let details = serie.to_smanga(false);
                if matches_filters(&serie, details.status, &types, &statuses, &adult) {
                    mangas.push(details);
                }
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga.url)?;
        let filename = self
            .fetch_index()
            .await?
            .into_iter()
            .find(|(key, _)| key == &slug)
            .map(|(_, filename)| filename)
            .ok_or_else(|| SourceError::Other(format!("no series with slug {slug}")))?;
        let serie = self.fetch_serie(&filename).await?;
        Ok(MangaUpdate {
            manga: serie.to_smanga(true),
            chapters: serie.chapter_list()?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, chapter_id) = chapter_path(&chapter.url)?;
        let filename = self
            .fetch_index()
            .await?
            .into_iter()
            .find(|(key, _)| key == &slug)
            .map_or_else(String::new, |(_, filename)| filename);
        let serie = self.fetch_serie(&filename).await?;
        let key = chapter_id.replace('-', ".");
        let details = serie.chapter(&key)?;
        let proxy = details.proxy()?;
        let image_url = if proxy.starts_with(IMG_PROXY_URL) {
            proxy.to_owned()
        } else {
            format!("{CUBARI_URL}{proxy}")
        };
        let images: Vec<String> = self.get_json(image_url).await?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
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

fn manga_slug(url: &str) -> Result<String, SourceError> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    segments
        .first()
        .map(|slug| (*slug).to_owned())
        .ok_or_else(|| SourceError::Other(format!("no slug in {url}")))
}

fn chapter_path(url: &str) -> Result<(String, String), SourceError> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let parts: Vec<&str> = path.split('/').collect();
    let slug = parts.get(1).copied().unwrap_or_default();
    let chapter = parts.get(2).copied().unwrap_or_default();
    if slug.is_empty() || chapter.is_empty() {
        return Err(SourceError::Other(format!("no chapter in {url}")));
    }
    Ok((slug.to_owned(), chapter.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_parameters_join_the_selected_values() {
        let state = GroupState::from_changes(TYPE_OPTIONS, &[], 0);
        assert_eq!(state.parameter(TYPE_OPTIONS), "os,series");
        assert_eq!(
            GroupState {
                flags: vec![false, false]
            }
            .parameter(TYPE_OPTIONS),
            "all"
        );
        assert_eq!(
            GroupState {
                flags: vec![true, false]
            }
            .parameter(TYPE_OPTIONS),
            "os"
        );
    }

    #[test]
    fn filter_matching_uses_substring_membership() {
        let serie: Serie = serde_json::from_str(
            r#"{"slug":"s","title":"T","description":"d","artist":"a","author":"a","cover":"c","os":true,"chapters":{}}"#,
        )
        .expect("serie");
        assert!(matches_filters(
            &serie,
            2,
            "os,series",
            "completed,ongoing",
            "18,normal"
        ));
        assert!(!matches_filters(&serie, 2, "series", "all", "all"));
        assert!(matches_filters(&serie, 2, "all", "all", "all"));
        assert!(!matches_filters(&serie, 1, "all", "completed", "all"));
    }

    #[test]
    fn slugs_and_chapters_come_from_the_url_path() {
        assert_eq!(manga_slug("/among-us").expect("slug"), "among-us");
        assert_eq!(
            chapter_path("/among-us/1-5").expect("chapter"),
            ("among-us".to_owned(), "1-5".to_owned())
        );
        assert!(chapter_path("/among-us").is_err());
    }
}
