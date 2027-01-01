mod html;
mod markdown;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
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
    ChapterDto, ChapterScript, build_chapters, parse_chapter_script, parse_details, parse_genres,
    parse_manga_list, parse_pages, parse_portal_short_link, parse_reader_series_slug,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Custom Base URL";
const CUSTOM_URL_DIALOG_MESSAGE: &str = "Leave blank to use the default URL.";
const MANHWALAND_PORTAL_URL: &str = "https://manhwaland.io/";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Update Terbaru", "modified"),
    ("Paling Banyak Dibaca", "views"),
    ("Terbaru Ditambahkan", "date"),
    ("Judul A–Z", "title"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Manga", "Manga"),
    ("Manhua", "Manhua"),
    ("Manhwa", "Manhwa"),
    ("Comic", "Comic"),
    ("Novel", "Novel"),
];

struct BaseUrlState {
    override_url: String,
    fetched_url: Option<String>,
    fetch_attempted: bool,
}

pub struct ManhwaIndo {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<BaseUrlState>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl ManhwaIndo {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: config.custom_base_url,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        let initial_url = config.base_url.clone();
        Self {
            config,
            info,
            net,
            now,
            base_url: Mutex::new(BaseUrlState {
                override_url: initial_url,
                fetched_url: None,
                fetch_attempted: false,
            }),
            genres: Mutex::new(None),
        }
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn current_base_url(&self) -> String {
        if !self.config.custom_base_url {
            return self.config.base_url.clone();
        }
        self.base_url.lock().map_or_else(
            |_| self.config.base_url.clone(),
            |state| state.override_url.clone(),
        )
    }

    fn base(&self) -> Result<Url, SourceError> {
        let raw = self.current_base_url();
        Url::parse(&raw).map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    async fn ensure_base_url(&self) {
        if !self.has_quirk(Quirk::ManhwalandPortalBaseUrl) {
            return;
        }
        let should_fetch = self.base_url.lock().is_ok_and(|mut state| {
            if state.fetch_attempted {
                false
            } else {
                state.fetch_attempted = true;
                true
            }
        });
        if !should_fetch {
            return;
        }
        if let Some(fetched) = self.fetch_portal_base_url().await
            && let Ok(mut state) = self.base_url.lock()
            && state.fetched_url.as_deref() != Some(fetched.as_str())
        {
            state.override_url.clone_from(&fetched);
            state.fetched_url = Some(fetched);
        }
    }

    async fn fetch_portal_base_url(&self) -> Option<String> {
        let portal_res = self
            .net
            .send(Request::get(MANHWALAND_PORTAL_URL))
            .await
            .ok()?
            .success()
            .ok()?;
        let short_link = {
            let portal_doc = Html::parse_document(&portal_res.text());
            let portal_base = doc_base_url(&portal_doc, &portal_res.url).ok()?;
            parse_portal_short_link(&portal_doc, &portal_base).ok()??
        };
        let current_res = self
            .net
            .send(Request::get(short_link.as_str()))
            .await
            .ok()?
            .success()
            .ok()?;
        let current = Url::parse(&current_res.url).ok()?;
        if current.host_str() == short_link.host_str() {
            return None;
        }
        let host = current.host_str()?;
        Some(format!("{}://{host}", current.scheme()))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let base = self.current_base_url();
        if self.has_quirk(Quirk::LegacyMangaUrlPrefix)
            && let Some(rest) = manga.url.strip_prefix("/manga/")
        {
            return format!("{base}/series/{rest}");
        }
        format!("{base}{}", manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.current_base_url(), chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        self.ensure_base_url().await;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn build_search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        {
            let mut segs = url.path_segments_mut().map_err(|()| {
                SourceError::Other("cannot build a path for the base url".to_owned())
            })?;
            segs.push("series");
            if page > 1 {
                segs.push("page");
                segs.push(&page.to_string());
            }
            segs.push("");
        }

        let mut pairs = url.query_pairs_mut();
        let trimmed_query = query.trim();
        if !trimmed_query.is_empty() {
            pairs.append_pair("title", trimmed_query);
        }
        if let Some(author) = text_filter(filters, 3) {
            pairs.append_pair("author", author);
        }
        if let Some(artist) = text_filter(filters, 4) {
            pairs.append_pair("artist", artist);
        }
        let sort = select_filter(filters, 0, SORT_OPTIONS).unwrap_or("modified");
        pairs.append_pair("sort", sort);
        if let Some(status) = select_filter(filters, 1, STATUS_OPTIONS).filter(|v| !v.is_empty()) {
            pairs.append_pair("status", status);
        }
        if let Some(kind) = select_filter(filters, 2, TYPE_OPTIONS).filter(|v| !v.is_empty()) {
            pairs.append_pair("type", kind);
        }
        if let Some(cached) = self.cached_genres() {
            for change in filters.iter().filter(|c| c.position == 5) {
                if let Some(item) = change.group_change.as_deref()
                    && item.check_box_state == Some(true)
                    && let Ok(idx) = usize::try_from(item.position)
                    && let Some((_, value)) = cached.get(idx)
                {
                    pairs.append_pair("genre[]", value);
                }
            }
        }
        drop(pairs);
        Ok(url)
    }

    async fn search_manga_list(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.ensure_base_url().await;
        let url = self.build_search_url(page, query, filters)?;
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        self.ensure_base_url().await;
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|s| s.filter(|seg| !seg.is_empty()).collect());
        let slug =
            if segments.len() == 2 && *segments.first().ok_or(SourceError::NotFound)? == "series" {
                Some((*segments.get(1).ok_or(SourceError::NotFound)?).to_owned())
            } else if segments.len() == 1
                && segments
                    .first()
                    .ok_or(SourceError::NotFound)?
                    .contains("-chapter-")
            {
                let (doc, doc_base) = self.get_doc(url.to_string()).await?;
                parse_reader_series_slug(&doc, &doc_base)?
            } else {
                None
            };
        let Some(slug) = slug else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/series/{slug}/"),
            ..SManga::default()
        };
        let update = self.fetch_update(manga, Vec::new(), false).await?;
        Ok(Some(update.manga))
    }

    async fn fetch_update(
        &self,
        manga: SManga,
        existing_chapters: Vec<SChapter>,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.ensure_base_url().await;
        let manga_url = self.manga_url(&manga);
        let (details, script) = {
            let (doc, base) = self.get_doc(manga_url).await?;
            let mut details = parse_details(&doc, &base)?;
            details.url.clone_from(&manga.url);
            details.initialized = true;
            let script = if fetch_chapters {
                Some(parse_chapter_script(&doc)?)
            } else {
                None
            };
            (details, script)
        };
        let chapters = match script {
            Some(script) => self.fetch_chapters(script).await?,
            None => existing_chapters,
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn fetch_chapters(&self, script: ChapterScript) -> Result<Vec<SChapter>, SourceError> {
        let dates: HashMap<i64, Option<i64>> =
            script.initial.iter().map(|ch| (ch.id, ch.date)).collect();
        let chapters = if script.initial.len() < script.total {
            let series_id = script
                .series_id
                .ok_or_else(|| SourceError::Other("missing seriesId".to_owned()))?;
            let mut url = self.base()?;
            url.set_path("/wp-json/agc/v1/chapters");
            url.query_pairs_mut().append_pair("series", &series_id);
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            serde_json::from_str::<Vec<ChapterDto>>(&response.text()).map_err(|error| {
                SourceError::Other(format!("invalid chapters API JSON: {error}"))
            })?
        } else {
            script.initial
        };
        Ok(build_chapters(chapters, &dates, (self.now)()))
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        self.ensure_base_url().await;
        let mut url = self.base()?;
        url.set_path("/series/");
        let (doc, _) = self.get_doc(url.to_string()).await?;
        let genres = parse_genres(&doc)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn build_filters(&self) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Select {
                name: "Urutkan".to_owned(),
                values: SORT_OPTIONS.iter().map(|(n, _)| (*n).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(n, _)| (*n).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tipe".to_owned(),
                values: TYPE_OPTIONS.iter().map(|(n, _)| (*n).to_owned()).collect(),
                default: 0,
            },
            Filter::Text {
                name: "Penulis".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Artist".to_owned(),
                default: String::new(),
            },
        ];
        if let Some(genres) = self.cached_genres() {
            filters.push(Filter::Group {
                name: "Genre".to_owned(),
                filters: genres
                    .into_iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name,
                        default: false,
                    })
                    .collect(),
            });
        } else {
            let _preload = self.load_genres().await;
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
        if !self.config.custom_base_url {
            return Vec::new();
        }
        let (current, default_url) = self.base_url.lock().map_or_else(
            |_| (self.config.base_url.clone(), self.config.base_url.clone()),
            |state| {
                let default_url = state
                    .fetched_url
                    .clone()
                    .unwrap_or_else(|| self.config.base_url.clone());
                let current = if state.override_url.trim().is_empty() {
                    default_url.clone()
                } else {
                    state.override_url.clone()
                };
                (current, default_url)
            },
        );
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(default_url),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_DIALOG_MESSAGE.to_owned()),
            text: None,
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

fn text_filter(filters: &[FilterChange], position: i32) -> Option<&str> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn select_filter(
    filters: &[FilterChange],
    position: i32,
    options: &[(&str, &'static str)],
) -> Option<&'static str> {
    let idx = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())?;
    options.get(idx).map(|(_, value)| *value)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn sanitize_custom_url(input: &str, default_url: &str) -> Option<String> {
    if input.trim().is_empty() {
        return Some(default_url.to_owned());
    }
    let parsed = absolute_url(input)?;
    let host = parsed.host_str()?;
    let port_str = match (parsed.scheme(), parsed.port()) {
        ("https", Some(443)) | ("http", Some(80)) | (_, None) => String::new(),
        (_, Some(port)) => format!(":{port}"),
    };
    Some(format!("{}://{host}{port_str}", parsed.scheme()))
}

#[async_trait]
impl Source for ManhwaIndo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let sort = FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        };
        self.search_manga_list(page, "", &[sort]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let sort = FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        };
        self.search_manga_list(page, "", &[sort]).await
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
        self.search_manga_list(page, query, filters).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if self.config.custom_base_url
            && position == 0
            && let PrefValue::Text(raw) = value
            && let Ok(mut state) = self.base_url.lock()
        {
            let default_url = state
                .fetched_url
                .as_deref()
                .unwrap_or(&self.config.base_url);
            if let Some(sanitized) = sanitize_custom_url(&raw, default_url) {
                state.override_url = sanitized;
            }
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(manga, chapters, fetch_chapters).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(self.chapter_url(ch)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.ensure_base_url().await;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_manga_url_prefix_rewrites_to_series() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let land = ManhwaIndo::new(
            sites::site("manhwalandmom").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        let indo = ManhwaIndo::new(sites::site("manhwaindo").unwrap(), net, clock);
        let legacy = SManga {
            url: "/manga/pick-up/".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            land.manga_url(&legacy),
            "https://link.manhwaland.land/series/pick-up/"
        );
        assert_eq!(
            indo.manga_url(&legacy),
            "https://www.manhwaindo.my/manga/pick-up/"
        );
    }

    #[test]
    fn sanitize_custom_url_normalizes_and_resets_blank() {
        assert_eq!(
            sanitize_custom_url("", "https://link.manhwaland.land").as_deref(),
            Some("https://link.manhwaland.land")
        );
        assert_eq!(
            sanitize_custom_url(
                "https://example.com:443/path",
                "https://link.manhwaland.land"
            )
            .as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            sanitize_custom_url("http://example.com:8080/a", "https://link.manhwaland.land")
                .as_deref(),
            Some("http://example.com:8080")
        );
        assert_eq!(
            sanitize_custom_url("not-a-url", "https://link.manhwaland.land"),
            None
        );
    }
}
