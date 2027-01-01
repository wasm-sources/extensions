mod description;
mod dto;
mod fetch;
mod filters;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::Net;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{InitialManga, manga_id};
use crate::fetch::other;
use crate::filters::Genre;
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const POPULAR_SORT: &str = "views_today";
const LATEST_SORT: &str = "latest";
const PREF_INCLUDE_TAGS: &str = "pref_include_tags";
const PREF_EXCLUDED_GENRES: &str = "pref_blacklist";

#[derive(Clone, Default)]
struct Prefs {
    include_tags: bool,
    excluded: Vec<String>,
}

pub struct MangaK {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<Genre>>>,
    prefs: Mutex<Prefs>,
}

impl MangaK {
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
            genres: Mutex::new(None),
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url).map_err(other)
    }

    fn api_url(&self) -> Result<Url, SourceError> {
        let base = self.base()?;
        let host = base
            .host_str()
            .ok_or_else(|| other("base url has no host"))?;
        Url::parse(&format!("https://api.{host}")).map_err(other)
    }

    fn resolve(&self, path: &str) -> Result<Url, SourceError> {
        let mut url = self.base()?.join(path).map_err(other)?;
        url.set_fragment(None);
        Ok(url)
    }

    fn manga_url(&self, manga: &SManga) -> Result<String, SourceError> {
        Ok(self.resolve(&manga.url)?.to_string())
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        Ok(self.resolve(&chapter.url)?.to_string())
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn prefs(&self) -> Prefs {
        self.prefs.lock().ok().map_or_default(|guard| guard.clone())
    }

    fn excluded_genres(&self) -> Vec<String> {
        self.prefs().excluded
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let genres = self.fetch_genres().await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
        Ok(())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let prefs = self.prefs();
        let genres = self.cached_genres().unwrap_or_default();
        let summary = if genres.is_empty() {
            "Open search filters in the browse screen once to load and sync genres."
        } else {
            "Select genres to always exclude from search and browse results."
        };
        vec![
            Preference::SwitchPreference {
                key: Some(PREF_INCLUDE_TAGS.to_owned()),
                title: Some("Include tags in genre list".to_owned()),
                summary: Some("Include tags alongside genres in manga details".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.include_tags),
                default: false,
            },
            Preference::MultiSelectListPreference {
                key: Some(PREF_EXCLUDED_GENRES.to_owned()),
                title: Some("Excluded genres".to_owned()),
                summary: Some(summary.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.excluded),
                default: Some(Vec::new()),
                dialog_title: None,
                dialog_message: None,
                entries: genres.iter().map(|genre| genre.name.clone()).collect(),
                entry_values: genres.iter().map(|genre| genre.slug.clone()).collect(),
            },
        ]
    }

    async fn filter_list(&self) -> Vec<Filter> {
        let cached = self.cached_genres();
        if cached.is_none() {
            let _preload = self.load_genres().await;
        }
        filters::filter_list(cached.as_deref(), &self.excluded_genres())
    }

    async fn search_list(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(match self.manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let genres = self.cached_genres().unwrap_or_default();
        let params = filters::search_params(
            page,
            query,
            changes,
            &genres,
            &self.excluded_genres(),
            self.has_quirk(Quirk::TagFilterYieldsToQuery),
        );
        self.fetch_list(params).await
    }

    async fn sorted_list(&self, sort: &str, page: i32) -> Result<MangasPage, SourceError> {
        let params = filters::list_params(sort, page, &self.excluded_genres());
        self.fetch_list(params).await
    }

    async fn title_by_slug(&self, slug: &str) -> Result<Option<InitialManga>, SourceError> {
        let url = format!("{}/{slug}", self.config.base_url);
        self.fetch_title(&url).await
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(slug) = title_slug(&segments) else {
            return Ok(None);
        };
        let Some(title) = self.title_by_slug(&slug).await? else {
            return Ok(None);
        };
        let mut manga = title.to_manga(self.prefs().include_tags, &format!("/{}", title.slug));
        manga.initialized = true;
        Ok(Some(manga))
    }

    fn slug_of(&self, path: &str) -> Result<String, SourceError> {
        let url = self.resolve(path)?;
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        title_slug(&segments).ok_or_else(|| other("manga url has no title slug"))
    }

    async fn genre_fallback(
        &self,
        details: &mut SManga,
        manga_url: &str,
    ) -> Result<(), SourceError> {
        if details.genre.is_some() || !self.has_quirk(Quirk::GenresFromPageWhenEmpty) {
            return Ok(());
        }
        let genres = self.fetch_page_genres(manga_url).await?;
        details.genre = (!genres.is_empty()).then(|| genres.join(", "));
        Ok(())
    }
}

fn title_slug(segments: &[&str]) -> Option<String> {
    match segments.first().copied()? {
        "" => None,
        "titles" => segments
            .get(1)
            .and_then(|segment| segment.split_once('-'))
            .map(|(_, slug)| slug)
            .filter(|slug| !slug.is_empty())
            .map(str::to_owned),
        first => Some(first.to_owned()),
    }
}

#[async_trait]
impl Source for MangaK {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.sorted_list(POPULAR_SORT, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.sorted_list(LATEST_SORT, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_list(page, query, filters).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.filter_list().await)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let include_tags = self.prefs().include_tags;
        let manga_url = self.manga_url(&manga)?;
        let slug = self.slug_of(&manga.url)?;
        let memo_id = manga_id(&manga);
        let resolved = match memo_id {
            None => Some(
                self.fetch_title(&manga_url)
                    .await?
                    .ok_or_else(|| other("Could not find manga details"))?,
            ),
            Some(_) => None,
        };
        let id = memo_id.or_else(|| resolved.as_ref().map(|title| title.id.clone()));
        let mut details = match (&resolved, fetch_details) {
            (Some(title), _) => title.to_manga(include_tags, &manga.url),
            (None, true) => self
                .fetch_title(&manga_url)
                .await?
                .ok_or_else(|| other("Could not find manga details"))?
                .to_manga(include_tags, &manga.url),
            (None, false) => manga.clone(),
        };
        if fetch_details {
            self.genre_fallback(&mut details, &manga_url).await?;
        }
        let chapters = if fetch_chapters {
            let id = id.ok_or_else(|| other("manga has no id"))?;
            self.fetch_chapters(&id, &slug).await?
        } else {
            chapters
        };
        details.initialized = true;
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
        let manga_url = manga.map(|manga| self.manga_url(manga)).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| self.chapter_url(chapter).map(Some))
            .collect::<Result<_, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let images = self
            .fetch_chapter_images(&self.chapter_url(chapter)?)
            .await?;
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
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_retrying(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_retrying(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Bool(include)) => prefs.include_tags = include,
                (1, PrefValue::Multi(excluded)) => prefs.excluded = excluded,
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_slugs_come_from_plain_and_id_paths() {
        assert_eq!(
            title_slug(&["mr-as-farm", "chapter-1"]).as_deref(),
            Some("mr-as-farm")
        );
        assert_eq!(
            title_slug(&["titles", "12-my-slug"]).as_deref(),
            Some("my-slug")
        );
        assert_eq!(title_slug(&["titles", "12"]), None);
        assert_eq!(title_slug(&[""]), None);
    }
}
