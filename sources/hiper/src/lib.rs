mod dto;
mod i18n;
pub mod sites;
mod title;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterDto, GenreDto, MangaDto, PageDto, WrapperContent, format_chapter_label,
    normalized_f64_bits,
};
use crate::i18n::{Strings, strings};
use crate::sites::{Quirk, Site};
use crate::title::{clean_title, is_valid_regex};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const LIMIT: i32 = 30;
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const MAX_RATING_PREF: &str = "MAX_RATING";
const MAX_RATING_DEFAULT: &str = "pornographic";
const MAX_RATING_ENTRIES: &[&str] = &["Pornographic", "Erotica", "Suggestive", "Safe"];
const MAX_RATING_VALUES: &[&str] = &["pornographic", "erotica", "suggestive", "safe"];
const SORT_VALUES: &[&str; 7] = &[
    "relevance",
    "popular",
    "score",
    "recent",
    "newest",
    "oldest",
    "alphabetical",
];
const TYPE_ENTRIES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Novel", "novel"),
    ("Webtoon", "webtoon"),
    ("One Shot", "one_shot"),
];
const STATUS_VALUES: &[&str] = &["ongoing", "completed", "hiatus", "cancelled"];
const REMOVE_TITLE_VERSION_PREF: &str = "REMOVE_TITLE_VERSION";
const REMOVE_TITLE_CUSTOM_PREF: &str = "REMOVE_TITLE_CUSTOM";
const NO_REMOVE_TITLE_BROWSING_PREF: &str = "NO_REMOVE_TITLE_BROWSING";

#[derive(Clone)]
struct Prefs {
    base_url: String,
    max_rating: String,
    remove_title_version: bool,
    custom_remove_title: String,
    no_clean_titles_while_browsing: bool,
}

#[derive(Serialize)]
struct TrpcEnvelope<T> {
    json: T,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchInput<'a> {
    q: &'a str,
    sort: &'a str,
    filters: SearchFilters,
    limit: i32,
    offset: i32,
    max_rating: &'a str,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchFilters {
    #[serde(skip_serializing_if = "Option::is_none")]
    genres: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_rating: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    r#type: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'static str>,
}

#[derive(Serialize)]
struct SlugInput<'a> {
    slug: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeriesIdInput {
    series_id: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChapterPagesInput<'a> {
    series_slug: &'a str,
    chapter_number: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    chapter_id: Option<Value>,
}

pub struct Hiper {
    config: Site,
    info: SourceInfo,
    intl: Strings,
    net: Net,
    prefs: Mutex<Prefs>,
    genres: Mutex<Option<Vec<String>>>,
}

impl Hiper {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let intl = strings(&config.lang);
        let prefs = Prefs {
            base_url: config.base_url.clone(),
            max_rating: MAX_RATING_DEFAULT.to_owned(),
            remove_title_version: false,
            custom_remove_title: String::new(),
            no_clean_titles_while_browsing: false,
        };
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
            intl,
            net,
            prefs: Mutex::new(prefs),
            genres: Mutex::new(None),
        }
    }

    fn has_title_cleaning(&self) -> bool {
        self.config.quirks.contains(&Quirk::TitleCleaning)
    }

    fn prefs_snapshot(&self) -> Prefs {
        self.prefs.lock().map_or_else(
            |_| Prefs {
                base_url: self.config.base_url.clone(),
                max_rating: MAX_RATING_DEFAULT.to_owned(),
                remove_title_version: false,
                custom_remove_title: String::new(),
                no_clean_titles_while_browsing: false,
            },
            |guard| guard.clone(),
        )
    }

    fn current_base_url(&self) -> String {
        self.prefs_snapshot().base_url
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.current_base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn attach_headers(&self, mut req: Request, base_url: &str) -> Request {
        req = req.header("Referer", format!("{base_url}/"));
        for (name, value) in &self.config.headers {
            req = req.header(name, value);
        }
        req
    }

    async fn send_request(&self, req: Request) -> Result<Response, SourceError> {
        let base_url = self.current_base_url();
        let req = self.attach_headers(req, &base_url);
        let response = self.net.send(req.clone()).await?;
        if response.code == 401 {
            let init_req = self
                .attach_headers(Request::get(format!("{base_url}/")), &base_url)
                .header(
                    "Accept",
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                );
            let _response = self.net.send(init_req).await;
            self.net.send(req).await
        } else {
            Ok(response)
        }
    }

    fn trpc_url(&self, procedure: &str, input: Option<&str>) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/api/trpc/{procedure}", self.current_base_url()))
            .map_err(|error| SourceError::Other(format!("invalid trpc url: {error}")))?;
        if let Some(json) = input {
            url.query_pairs_mut().append_pair("input", json);
        }
        Ok(url)
    }

    async fn trpc<T: DeserializeOwned>(
        &self,
        procedure: &str,
        input: Option<&str>,
        ensure_success: bool,
    ) -> Result<Option<T>, SourceError> {
        let url = self.trpc_url(procedure, input)?;
        let req = Request::get(url.as_str()).header("X-Requested-With", "XMLHttpRequest");
        let response = self.send_request(req).await?;
        let response = if ensure_success {
            response.success()?
        } else {
            response
        };
        let value: Value = match serde_json::from_slice(&response.body) {
            Ok(val) => val,
            Err(_) if !ensure_success => return Ok(None),
            Err(error) => return Err(SourceError::Other(format!("invalid trpc json: {error}"))),
        };
        let Some(inner) = value
            .get("result")
            .and_then(|res| res.get("data"))
            .and_then(|data| data.get("json"))
            .filter(|node| !node.is_null())
        else {
            return Ok(None);
        };
        match serde_json::from_value::<T>(inner.clone()) {
            Ok(parsed) => Ok(Some(parsed)),
            Err(_) if !ensure_success => Ok(None),
            Err(error) => Err(SourceError::Other(format!("trpc decode failed: {error}"))),
        }
    }

    fn get_slug_from_url(&self, url: &Url) -> Result<String, SourceError> {
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() == Some(self.config.manga_path.as_str())
            && let Some(slug) = segments.get(1).copied().filter(|seg| !seg.is_empty())
        {
            return Ok(slug.to_owned());
        }
        Err(SourceError::Other(format!(
            "Migrate from {} to {}",
            self.config.name, self.config.name
        )))
    }

    fn get_slug(&self, path_or_url: &str) -> Result<String, SourceError> {
        let resolved = self.base()?.join(path_or_url).map_err(|_error| {
            SourceError::Other(format!(
                "Migrate from {} to {}",
                self.config.name, self.config.name
            ))
        })?;
        self.get_slug_from_url(&resolved)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.current_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let slug = self.get_slug(&chapter.url)?;
        let num = format_chapter_label(chapter_number(chapter));
        Ok(format!(
            "{}/{}/{slug}/{num}",
            self.current_base_url(),
            self.config.manga_path
        ))
    }

    async fn query_search(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        filters: SearchFilters,
    ) -> Result<MangasPage, SourceError> {
        let prefs = self.prefs_snapshot();
        let payload = TrpcEnvelope {
            json: SearchInput {
                q: query,
                sort,
                filters,
                limit: LIMIT,
                offset: (page - 1) * LIMIT,
                max_rating: &prefs.max_rating,
            },
        };
        let encoded = serde_json::to_string(&payload)
            .map_err(|error| SourceError::Other(format!("encode search input: {error}")))?;
        let Some(wrapper) = self
            .trpc::<WrapperContent>("search.query", Some(&encoded), true)
            .await?
        else {
            return Ok(MangasPage::default());
        };
        let has_next_page = !wrapper.hits.is_empty();
        let mangas = wrapper
            .hits
            .into_iter()
            .map(|dto| self.apply_browsing_title_cleaning(dto.into_smanga(&self.config.manga_path)))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn apply_browsing_title_cleaning(&self, mut manga: SManga) -> SManga {
        if !self.has_title_cleaning() {
            return manga;
        }
        let prefs = self.prefs_snapshot();
        if !prefs.no_clean_titles_while_browsing {
            if let Some(title) = manga.title.as_deref() {
                manga.title = Some(clean_title(
                    title,
                    &prefs.custom_remove_title,
                    prefs.remove_title_version,
                ));
            }
        } else if prefs.remove_title_version || !prefs.custom_remove_title.is_empty() {
            manga.initialized = false;
        }
        manga
    }

    fn apply_details_title_cleaning(&self, mut manga: SManga) -> SManga {
        if !self.has_title_cleaning() {
            return manga;
        }
        let Some(original_title) = manga.title.clone() else {
            return manga;
        };
        let prefs = self.prefs_snapshot();
        let cleaned = clean_title(
            &original_title,
            &prefs.custom_remove_title,
            prefs.remove_title_version,
        );
        if cleaned != original_title.trim() {
            if !original_title.trim().is_empty()
                && !manga.alt_titles.iter().any(|t| t == original_title.trim())
            {
                manga.alt_titles.insert(0, original_title.trim().to_owned());
            }
            manga.title = Some(cleaned);
        }
        manga
    }

    async fn get_manga_by_slug(&self, slug: &str) -> Result<SManga, SourceError> {
        let encoded = serde_json::to_string(&TrpcEnvelope {
            json: SlugInput { slug },
        })
        .map_err(|error| SourceError::Other(format!("encode slug input: {error}")))?;
        let dto = self
            .trpc::<MangaDto>("series.bySlugWithGenres", Some(&encoded), true)
            .await?
            .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))?;
        Ok(self.apply_details_title_cleaning(dto.into_smanga(&self.config.manga_path)))
    }

    async fn get_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let slug = self.get_slug(&manga.url)?;
        self.get_manga_by_slug(&slug).await
    }

    async fn get_chapter_list(&self, manga: &SManga) -> Result<Option<Vec<SChapter>>, SourceError> {
        let manga_id = manga
            .memo
            .get("mangaId")
            .and_then(Value::as_i64)
            .or_else(|| {
                manga
                    .url
                    .rsplit_once('#')
                    .and_then(|(_, tail)| tail.parse::<i64>().ok())
            });
        let Some(manga_id) = manga_id else {
            return Ok(None);
        };
        let encoded = serde_json::to_string(&TrpcEnvelope {
            json: SeriesIdInput {
                series_id: manga_id,
            },
        })
        .map_err(|error| SourceError::Other(format!("encode chapters input: {error}")))?;
        let chapters = self
            .trpc::<Vec<ChapterDto>>("series.chapters", Some(&encoded), true)
            .await?
            .ok_or_else(|| SourceError::Other("missing chapters list".to_owned()))?;
        let mut seen = HashSet::new();
        let mapped = chapters
            .into_iter()
            .map(|dto| {
                let is_duplicate = !seen.insert(normalized_f64_bits(dto.number));
                dto.into_schapter(&manga.url, is_duplicate)
            })
            .collect();
        Ok(Some(mapped))
    }

    async fn fetch_pages(&self, chapter: &SChapter) -> Result<Option<Vec<Page>>, SourceError> {
        let slug = self.get_slug(&chapter.url)?;
        let chapter_id = chapter.memo.get("chapterId").cloned();
        let encoded = serde_json::to_string(&TrpcEnvelope {
            json: ChapterPagesInput {
                series_slug: &slug,
                chapter_number: chapter_number(chapter),
                chapter_id,
            },
        })
        .map_err(|error| SourceError::Other(format!("encode pages input: {error}")))?;
        let pages = self
            .trpc::<Vec<PageDto>>("reader.chapterPages", Some(&encoded), false)
            .await?;
        Ok(pages.map(|list| list.into_iter().map(PageDto::into_page).collect()))
    }

    async fn load_genres(&self) -> Result<Vec<String>, SourceError> {
        if let Ok(guard) = self.genres.lock()
            && let Some(cached) = guard.as_ref()
        {
            return Ok(cached.clone());
        }
        let fetched = self
            .trpc::<Vec<GenreDto>>("search.genres", None, true)
            .await?
            .unwrap_or_default();
        let names: Vec<String> = fetched.into_iter().map(|g| g.name).collect();
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(names.clone());
        }
        Ok(names)
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn base_filters(&self) -> Vec<Filter> {
        let mut ratings = vec![self.intl.status_all.to_owned()];
        ratings.extend(MAX_RATING_ENTRIES.iter().map(|entry| (*entry).to_owned()));
        let mut types = vec![self.intl.status_all.to_owned()];
        types.extend(TYPE_ENTRIES.iter().map(|(label, _)| (*label).to_owned()));
        vec![
            Filter::Select {
                name: self.intl.sort_by_filter_title.to_owned(),
                values: vec![
                    self.intl.sort_by_relevance.to_owned(),
                    self.intl.sort_by_popular.to_owned(),
                    self.intl.sort_by_score.to_owned(),
                    self.intl.sort_by_recent.to_owned(),
                    self.intl.sort_by_newest.to_owned(),
                    self.intl.sort_by_oldest.to_owned(),
                    "A-Z".to_owned(),
                ],
                default: 0,
            },
            Filter::Select {
                name: self.intl.rating_filter_title.to_owned(),
                values: ratings,
                default: 0,
            },
            Filter::Select {
                name: self.intl.type_filter_title.to_owned(),
                values: types,
                default: 0,
            },
            Filter::Select {
                name: self.intl.status_filter_title.to_owned(),
                values: vec![
                    self.intl.status_all.to_owned(),
                    self.intl.status_ongoing.to_owned(),
                    self.intl.status_completed.to_owned(),
                    self.intl.status_onhiatus.to_owned(),
                    self.intl.status_canceled.to_owned(),
                ],
                default: 0,
            },
        ]
    }

    async fn build_filters(&self) -> Vec<Filter> {
        let mut filters = self.base_filters();
        let Some(genres) = self.cached_genres() else {
            let _preload = self.load_genres().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: self.intl.filter_fetch_hint.to_owned(),
            });
            return filters;
        };
        if !genres.is_empty() {
            filters.push(Filter::Group {
                name: self.intl.genre_filter_title.to_owned(),
                filters: genres
                    .into_iter()
                    .map(|name| Filter::CheckBox {
                        name,
                        default: false,
                    })
                    .collect(),
            });
        }
        filters
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let prefs = self.prefs_snapshot();
        let mut out = Vec::new();
        if self.config.custom_base_url {
            out.push(Preference::EditTextPreference {
                key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
                title: Some(self.intl.custom_url_title.to_owned()),
                summary: Some(prefs.base_url.clone()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.base_url),
                default: Some(self.config.base_url.clone()),
                dialog_title: Some(self.intl.custom_url_title.to_owned()),
                dialog_message: Some(self.intl.custom_url_dialog_message.to_owned()),
                text: None,
            });
        }
        out.push(Preference::ListPreference {
            key: Some(MAX_RATING_PREF.to_owned()),
            title: Some(self.intl.pref_rating_title.to_owned()),
            summary: Some(format!("{} %s", self.intl.pref_rating_summary)),
            visible: true,
            enabled: true,
            current_value: Some(prefs.max_rating),
            default: Some(MAX_RATING_DEFAULT.to_owned()),
            entries: MAX_RATING_ENTRIES
                .iter()
                .map(|entry| (*entry).to_owned())
                .collect(),
            entry_values: MAX_RATING_VALUES
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
        });
        if self.has_title_cleaning() {
            out.push(Preference::CheckBoxPreference {
                key: Some(format!("{REMOVE_TITLE_VERSION_PREF}_{}", self.config.lang)),
                title: Some("Remove version information from entry titles".to_owned()),
                summary: Some(
                    "This removes version tags like '(Official)' or '(Uncensored)' from entry titles and helps identify duplicate entries in your library. To update existing entries, remove them from your library (unfavorite) and refresh manually. You might also want to clear the database in advanced settings."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.remove_title_version),
                default: false,
            });
            out.push(Preference::EditTextPreference {
                key: Some(format!("{REMOVE_TITLE_CUSTOM_PREF}_{}", self.config.lang)),
                title: Some("Custom regex to be removed from title".to_owned()),
                summary: Some(prefs.custom_remove_title.clone()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.custom_remove_title.clone()),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            });
            out.push(Preference::CheckBoxPreference {
                key: Some(NO_REMOVE_TITLE_BROWSING_PREF.to_owned()),
                title: Some("Don't apply title cleaning in browsing/search results".to_owned()),
                summary: Some(
                    "Don't apply the 2 options above when browsing or searching for manga, but still apply them in manga details."
                        .to_owned(),
                ),
                visible: prefs.remove_title_version || !prefs.custom_remove_title.is_empty(),
                enabled: true,
                current_value: Some(prefs.no_clean_titles_while_browsing),
                default: false,
            });
        }
        out
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .send_request(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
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

fn chapter_number(chapter: &SChapter) -> f64 {
    if let Some(num) = chapter
        .number
        .as_deref()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
    {
        return num;
    }
    if chapter.chapter_number > 0.0 {
        f64::from(chapter.chapter_number)
    } else {
        let trimmed = chapter.url.trim_matches('/');
        let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
        let after_dash = last.split_once('-').map_or(last, |(_, rest)| rest);
        after_dash.parse::<f64>().unwrap_or(1.0)
    }
}

fn select_index(change: &FilterChange) -> usize {
    change
        .select_state
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for Hiper {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.query_search(page, "", "popular", SearchFilters::default())
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.query_search(page, "", "recent", SearchFilters::default())
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            let slug = self.get_slug_from_url(&url)?;
            let manga = self.get_manga_by_slug(&slug).await?;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let mut sort = SORT_VALUES[0];
        let mut search_filters = SearchFilters::default();
        let mut checked_genre_positions = Vec::new();
        for change in filters {
            match change.position {
                0 => {
                    let idx = select_index(change);
                    if let Some(value) = SORT_VALUES.get(idx) {
                        sort = value;
                    }
                }
                1 => {
                    let idx = select_index(change);
                    if idx > 0 {
                        search_filters.content_rating = MAX_RATING_VALUES.get(idx - 1).copied();
                    }
                }
                2 => {
                    let idx = select_index(change);
                    if idx > 0 {
                        search_filters.r#type = TYPE_ENTRIES.get(idx - 1).map(|(_, value)| *value);
                    }
                }
                3 => {
                    let idx = select_index(change);
                    if idx > 0 {
                        search_filters.status = STATUS_VALUES.get(idx - 1).copied();
                    }
                }
                4 => {
                    if let Some(child) = change.group_change.as_deref()
                        && child.check_box_state == Some(true)
                    {
                        checked_genre_positions.push(child.position);
                    }
                }
                _ => {}
            }
        }
        if !checked_genre_positions.is_empty() {
            let genres = self.load_genres().await?;
            let checked: Vec<String> = checked_genre_positions
                .into_iter()
                .filter_map(|pos| {
                    usize::try_from(pos)
                        .ok()
                        .and_then(|idx| genres.get(idx))
                        .cloned()
                })
                .collect();
            if !checked.is_empty() {
                search_filters.genres = Some(checked);
            }
        }
        self.query_search(page, query, sort, search_filters).await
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
        let offset = usize::from(self.config.custom_base_url);
        if let Ok(mut prefs) = self.prefs.lock() {
            if self.config.custom_base_url && position == 0 {
                if let PrefValue::Text(text) = value
                    && let Some(sanitized) = sanitize_custom_url(&text, &self.config.base_url)
                {
                    prefs.base_url = sanitized;
                }
            } else if position == offset {
                if let PrefValue::Text(text) = value {
                    prefs.max_rating = text;
                }
            } else if self.has_title_cleaning() {
                match (position - offset, value) {
                    (1, PrefValue::Bool(enabled)) => prefs.remove_title_version = enabled,
                    (2, PrefValue::Text(pattern)) if is_valid_regex(&pattern) => {
                        prefs.custom_remove_title = pattern;
                    }
                    (3, PrefValue::Bool(enabled)) => {
                        prefs.no_clean_titles_while_browsing = enabled;
                    }
                    _ => {}
                }
            }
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
        let mut updated_manga = if fetch_details {
            self.get_manga_details(&manga).await?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            if let Some(list) = self.get_chapter_list(&updated_manga).await? {
                list
            } else {
                updated_manga = self.get_manga_details(&updated_manga).await?;
                self.get_chapter_list(&updated_manga)
                    .await?
                    .ok_or_else(|| SourceError::Other("missing mangaId".to_owned()))?
            }
        } else {
            chapters
        };
        updated_manga.initialized = true;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.manga_url(item));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(self.chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if let Some(pages) = self.fetch_pages(chapter).await?
            && !pages.is_empty()
        {
            return Ok(pages);
        }
        Err(SourceError::Other("Failed to get headers".to_owned()))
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
    fn custom_url_sanitization_matches_kotlin() {
        assert_eq!(
            sanitize_custom_url("", "https://hiperdex.tv").as_deref(),
            Some("https://hiperdex.tv")
        );
        assert_eq!(
            sanitize_custom_url("https://example.com:443/path", "https://hiperdex.tv").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            sanitize_custom_url("http://example.com:8080/a", "https://hiperdex.tv").as_deref(),
            Some("http://example.com:8080")
        );
        assert_eq!(
            sanitize_custom_url("not a url", "https://hiperdex.tv"),
            None
        );
    }

    #[test]
    fn chapter_number_fallback_parses_legacy_urls() {
        let with_num = SChapter {
            url: "/manga/slug/188.0".to_owned(),
            chapter_number: 188.0,
            ..SChapter::default()
        };
        assert_eq!(
            normalized_f64_bits(chapter_number(&with_num)),
            normalized_f64_bits(188.0)
        );
        let legacy = SChapter {
            url: "/manga/slug/chapter-42.5/".to_owned(),
            chapter_number: -1.0,
            ..SChapter::default()
        };
        assert_eq!(
            normalized_f64_bits(chapter_number(&legacy)),
            normalized_f64_bits(42.5)
        );
    }

    #[tokio::test]
    async fn hiperdex_preferences_and_title_cleaning_work() -> Result<(), SourceError> {
        let source = Hiper::new(
            sites::site("hiperdex").unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        );
        let prefs = source.preferences().await?;
        assert_eq!(prefs.len(), 5);
        assert!(matches!(
            prefs.get(4).expect("expected test fixture entry"),
            Preference::CheckBoxPreference { visible: false, .. }
        ));
        let prefs = source.set_preference(2, PrefValue::Bool(true)).await?;
        assert!(matches!(
            prefs.get(4).expect("expected test fixture entry"),
            Preference::CheckBoxPreference { visible: true, .. }
        ));
        let manga = SManga {
            title: Some("Test Title (Official)".to_owned()),
            description: Some("Desc".to_owned()),
            ..SManga::default()
        };
        let cleaned = source.apply_details_title_cleaning(manga);
        assert_eq!(cleaned.title.as_deref(), Some("Test Title"));
        assert_eq!(cleaned.description.as_deref(), Some("Desc"));
        assert_eq!(cleaned.alt_titles, vec!["Test Title (Official)".to_owned()]);
        Ok(())
    }
}
