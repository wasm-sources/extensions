mod date;
mod html;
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
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::doc_base_url;
use crate::parse::{
    parse_chapters, parse_details, parse_genres, parse_homepage_popular, parse_manga_list,
    parse_pages,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SEARCH_HINT: &str = "Ignored when using text search";
const GENRE_ALL: &str = "All";
const SPANISH_GENRES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Acción", "accion"),
    ("Adulto", "adulto"),
    ("Aventura", "aventura"),
    ("Ciencia ficción", "ciencia-ficcion"),
    ("Comedia", "comedia"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Familia", "familia"),
    ("Fantasía", "fantasia"),
    ("Harem", "harem"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Maduro", "maduro"),
    ("Magia", "magia"),
    ("Recuentos de la vida", "recuentos-de-la-vida"),
    ("Reencarnación", "reencarnacion"),
    ("Romance", "romance"),
    ("Seinen", "seinen"),
    ("Shonen", "shonen"),
    ("Sin censura", "sin-censura"),
    ("Smut", "smut"),
    ("Sobrenatural", "sobrenatural"),
    ("Supervivencia", "supervivencia"),
    ("Vida escolar", "vida-escolar"),
];

pub struct Yiimanga {
    config: Site,
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl Yiimanga {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let id = config.id;
        let info = SourceInfo {
            id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: config
                .supports_latest
                .unwrap_or_else(|| config.popular_path.is_some()),
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            genres: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn list_url(&self, segments: &[&str], page: i32) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        let page = page.to_string();
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build a path for the base url".to_owned()))?
            .extend(segments.iter().copied())
            .push("page")
            .push(&page)
            .push("");
        Ok(url)
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn genre_url(&self, slug: &str, page: i32) -> Result<Url, SourceError> {
        let path = self.config.genre_path.as_str();
        if !self.has_quirk(Quirk::GenrePageWithoutSegment) {
            return self.list_url(&[path, slug], page);
        }
        let mut url = self.base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build a path for the base url".to_owned()))?
            .extend([path, slug, &page.to_string(), ""]);
        Ok(url)
    }

    fn search_url(&self, query: &str, page: i32) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        url.set_path("/search/");
        url.query_pairs_mut()
            .append_pair(&self.config.search_param, query)
            .append_pair("page", &page.to_string());
        Ok(url)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base)
    }

    async fn fetch_update(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some(self.config.manga_path.as_str()) {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/{}/{slug}/", self.config.manga_path),
            ..SManga::default()
        };
        Ok(Some(self.fetch_update(manga).await?.manga))
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Ok(guard) = self.genres.lock()
            && let Some(genres) = guard.as_ref()
        {
            return Ok(genres.clone());
        }
        let (doc, base) = self.get_doc(self.config.base_url.clone()).await?;
        let genres = parse_genres(&doc, &base)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn genre_slug(&self, filters: &[FilterChange]) -> Result<Option<String>, SourceError> {
        let Some(state) = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
        else {
            return Ok(None);
        };
        let state = usize::try_from(state).unwrap_or(0);
        if self.has_quirk(Quirk::SpanishGenreFilters) {
            return Ok(SPANISH_GENRES
                .get(state)
                .filter(|(_, slug)| !slug.is_empty())
                .map(|(_, slug)| (*slug).to_owned()));
        }
        let genres = self.load_genres().await?;
        let slug = if state == 0 {
            String::new()
        } else {
            genres
                .get(state - 1)
                .map_or_else(String::new, |(_, slug)| slug.clone())
        };
        Ok((!slug.is_empty()).then_some(slug))
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn build_filters(&self) -> Vec<Filter> {
        if self.has_quirk(Quirk::SpanishGenreFilters) {
            return vec![
                Filter::Header {
                    name: "Se ignora al buscar por texto".to_owned(),
                },
                Filter::Select {
                    name: "Género".to_owned(),
                    values: SPANISH_GENRES
                        .iter()
                        .map(|(name, _)| (*name).to_owned())
                        .collect(),
                    default: 0,
                },
            ];
        }
        if !self.config.supports_filter_fetching {
            return Vec::new();
        }
        if self.cached_genres().is_none() {
            let _preload = self.load_genres().await;
            return vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }];
        }
        let mut values = vec![GENRE_ALL.to_owned()];
        values.extend(
            self.cached_genres()
                .unwrap_or_default()
                .into_iter()
                .map(|(name, _)| name),
        );
        vec![
            Filter::Header {
                name: SEARCH_HINT.to_owned(),
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values,
                default: 0,
            },
        ]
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
impl Source for Yiimanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.has_quirk(Quirk::HomepagePopular) {
            let (doc, base) = self.get_doc(self.base()?.to_string()).await?;
            return parse_homepage_popular(&doc, &base);
        }
        let Some(path) = &self.config.popular_path else {
            return self.latest(page).await;
        };
        let mut url = self.list_url(&[path.as_str()], page)?;
        url.query_pairs_mut().append_pair("order", "views");
        self.fetch_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.list_url(&[], page)?;
        self.fetch_list(&url).await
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
        if !query.trim().is_empty() {
            let url = self.search_url(query, page)?;
            return self.fetch_list(&url).await;
        }
        let Some(slug) = self.genre_slug(filters).await? else {
            return self.latest(page).await;
        };
        let url = self.genre_url(&slug, page)?;
        self.fetch_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(manga).await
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
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base)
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

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_url_accepts_http_and_https_only() {
        assert!(absolute_url(" https://manhwaddict.com/manga/a/ ").is_some());
        assert!(absolute_url("http://manhwaddict.com/manga/a/").is_some());
        assert!(absolute_url("ftp://manhwaddict.com/manga/a/").is_none());
        assert!(absolute_url("love").is_none());
        assert!(absolute_url("").is_none());
    }

    #[test]
    fn list_urls_match_the_theme() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Yiimanga::new(
            sites::site("manhwagalaxy").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            source.list_url(&[], 2)?.as_str(),
            "https://manhwagalaxy.com/page/2/"
        );
        assert_eq!(
            source.list_url(&["genre", "action"], 3)?.as_str(),
            "https://manhwagalaxy.com/genre/action/page/3/"
        );
        assert_eq!(
            source.search_url("a b", 1)?.as_str(),
            "https://manhwagalaxy.com/search/?q=a+b&page=1"
        );
        Ok(())
    }

    #[test]
    fn genre_route_uses_site_path_and_optional_page_segment() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let spanish = Yiimanga::new(
            sites::site("tmomanhwa").map_err(SourceError::Other)?,
            net.clone(),
            Arc::clone(&clock),
        );
        let toon = Yiimanga::new(
            sites::site("toongodcc").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            spanish.genre_url("accion", 3)?.as_str(),
            "https://tmomanhwa.com/genero/accion/page/3/"
        );
        assert_eq!(
            toon.genre_url("action", 3)?.as_str(),
            "https://toongod.cc/genre/action/3/"
        );
        Ok(())
    }

    #[tokio::test]
    async fn filters_stay_empty_without_filter_fetching() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Yiimanga::new(sites::site("manhwaddict").unwrap(), net, clock);
        assert_eq!(source.filters().await?, Vec::new());
        Ok(())
    }

    #[tokio::test]
    async fn filter_fetching_sites_show_the_hint_until_loaded() -> Result<(), SourceError> {
        let net = Net::Tape("unused-tape".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Yiimanga::new(sites::site("hentai20lol").unwrap(), net, clock);
        let filters = source.filters().await?;
        assert!(
            matches!(filters.as_slice(), [Filter::Header { name }] if name == FILTER_HINT),
            "unexpected filters: {filters:?}"
        );
        Ok(())
    }
}
