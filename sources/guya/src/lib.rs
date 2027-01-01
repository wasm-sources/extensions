mod dto;
mod parse;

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
use indexmap::IndexMap;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{SeriesDetailsDto, SeriesDto};
use crate::parse::{
    build_page_list, details_to_manga, filter_by_lang_suffix, parse_chapter_list, series_to_manga,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SLUG_PREFIX: &str = "slug:";
const SCANLATOR_PREFERENCE: &str = "SCANLATOR_PREFERENCE";
const SCANLATOR_DEFAULT: &str = "1";
const SCANLATOR_SUMMARY: &str = "Current: %s\n\n\
This setting sets the scanlation group to prioritize \
on chapter refresh/update. It will get the next available if \
your preferred scanlator isn't an option (yet).";

pub struct Guya {
    config: Site,
    info: SourceInfo,
    net: Net,
    scanlators: Mutex<IndexMap<String, String>>,
    preferred_scanlator: Mutex<Option<String>>,
}

impl Guya {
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
            scanlators: Mutex::new(IndexMap::new()),
            preferred_scanlator: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn xhr_get(url: String) -> Request {
        Request::get(url).header("X-Requested-With", "XMLHttpRequest")
    }

    async fn update_scanlators(&self) {
        let empty = self.scanlators.lock().is_ok_and(|guard| guard.is_empty());
        if !empty {
            return;
        }
        let url = format!("{}/api/get_all_groups/", self.config.base_url);
        let Ok(response) = self.net.send(Self::xhr_get(url)).await else {
            return;
        };
        let Ok(response) = response.success() else {
            return;
        };
        let Ok(groups) = serde_json::from_slice::<IndexMap<String, String>>(&response.body) else {
            return;
        };
        if let Ok(mut guard) = self.scanlators.lock() {
            *guard = groups;
        }
    }

    async fn fetch_all_series(&self) -> Result<IndexMap<String, SeriesDto>, SourceError> {
        self.update_scanlators().await;
        let url = format!("{}/api/get_all_series/", self.config.base_url);
        let response = self.net.send(Self::xhr_get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))
    }

    async fn fetch_series(&self, slug: &str) -> Result<SeriesDetailsDto, SourceError> {
        let url = format!("{}/api/series/{slug}/", self.config.base_url);
        let response = self.net.send(Self::xhr_get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid series details json: {error}")))
    }

    fn filter_mangas(&self, page: MangasPage) -> Result<MangasPage, SourceError> {
        if self.config.quirks.contains(&Quirk::FilterByLangSuffix) {
            filter_by_lang_suffix(&self.config.lang, page)
        } else {
            Ok(page)
        }
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/reader/series/{}/", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!(
            "{}/read/manga/{}/1/",
            self.config.base_url,
            chapter.url.replace('.', "-")
        )
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let Some(slug) = url.path_segments().and_then(|mut segments| segments.nth(2)) else {
            return Ok(None);
        };
        let series = self.fetch_series(slug).await?;
        Ok(Some(details_to_manga(&self.config.base_url, &series)))
    }

    fn preferred_scanlator(&self) -> Option<String> {
        self.preferred_scanlator
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (entry_values, entries) = self.scanlators.lock().map_or_default(|guard| {
            let keys: Vec<String> = guard.keys().cloned().collect();
            let vals: Vec<String> = guard.values().cloned().collect();
            (keys, vals)
        });
        let current_value = self
            .preferred_scanlator()
            .or_else(|| Some(SCANLATOR_DEFAULT.to_owned()));
        vec![Preference::ListPreference {
            key: Some(SCANLATOR_PREFERENCE.to_owned()),
            title: Some("Preferred scanlator".to_owned()),
            summary: Some(SCANLATOR_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value,
            default: Some(SCANLATOR_DEFAULT.to_owned()),
            entries,
            entry_values,
        }]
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
impl Source for Guya {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let series = self.fetch_all_series().await?;
        let mangas = series
            .into_iter()
            .map(|(title, dto)| series_to_manga(&self.config.base_url, title, &dto))
            .collect();
        self.filter_mangas(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut entries: Vec<(String, SeriesDto)> =
            self.fetch_all_series().await?.into_iter().collect();
        entries.sort_by_key(|(_, dto)| std::cmp::Reverse(dto.last_updated));
        let mangas = entries
            .into_iter()
            .map(|(title, dto)| series_to_manga(&self.config.base_url, title, &dto))
            .collect();
        self.filter_mangas(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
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
        let series = self.fetch_all_series().await?;
        let mangas = if let Some(slug) = query.strip_prefix(SLUG_PREFIX) {
            series
                .into_iter()
                .filter(|(_, dto)| dto.slug == slug)
                .map(|(title, dto)| series_to_manga(&self.config.base_url, title, &dto))
                .collect()
        } else {
            let needle = query.to_lowercase();
            series
                .into_iter()
                .filter(|(title, _)| title.to_lowercase().contains(&needle))
                .map(|(title, dto)| series_to_manga(&self.config.base_url, title, &dto))
                .collect()
        };
        self.filter_mangas(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
            && let PrefValue::Text(val) = value
            && let Ok(mut guard) = self.preferred_scanlator.lock()
        {
            *guard = Some(val);
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.fetch_series(&manga.url).await?;
        let mut details = details_to_manga(&self.config.base_url, &series);
        details.title.clone_from(&manga.title);
        details.initialized = true;
        let preferred = self.preferred_scanlator();
        let chapters = parse_chapter_list(&series, &manga.url, preferred.as_deref())?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter.url.split('/').next().unwrap_or_default();
        let series = self.fetch_series(slug).await?;
        build_page_list(&self.config.base_url, &series, chapter)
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

    #[test]
    fn manga_and_chapter_urls_match_theme() {
        let source = Guya::new(
            sites::site("guya").unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        );
        let manga = SManga {
            url: "Kaguya-Wants-To-Be-Confessed-To".to_owned(),
            ..SManga::default()
        };
        let chapter = SChapter {
            url: "Kaguya-Wants-To-Be-Confessed-To/12.5".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.manga_url(&manga),
            "https://guya.cubari.moe/reader/series/Kaguya-Wants-To-Be-Confessed-To/"
        );
        assert_eq!(
            source.chapter_url(&chapter),
            "https://guya.cubari.moe/read/manga/Kaguya-Wants-To-Be-Confessed-To/12-5/1/"
        );
    }
}
