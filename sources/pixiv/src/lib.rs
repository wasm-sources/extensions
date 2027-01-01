mod dto;
mod filters;
mod target;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    ApiResponse, Illust, IllustDetails, IllustPages, IllustsDetails, NextData, PageUrls, Rankings,
    Results, SeriesContents, SeriesDetails, UserInfo, string_of,
};
use crate::filters::{FilterState, Predicates, build_filter_list};
use crate::target::Target;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.pixiv.net";
const PREF_IMAGE_QUALITY: &str = "pref_image_quality";
const DEFAULT_IMAGE_QUALITY: &str = "original";
const TARGET_RESULTS: usize = 50;
const RESULTS_PER_PAGE: usize = 36;
const MAX_WINDOW_SIZE: usize = 1000;
const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const QUALITY_ORDER: [&str; 4] = ["thumb_mini", "small", "regular", "original"];

#[derive(Default)]
struct Buffer<T> {
    page: i32,
    items: VecDeque<T>,
    done: bool,
}

#[derive(Clone, Default)]
struct SearchSpec {
    word: String,
    mode: String,
    kind: Option<String>,
    order: Option<String>,
    rating: Option<String>,
    date_before: Option<String>,
    date_after: Option<String>,
}

#[derive(Default)]
struct Session {
    popular: Buffer<SManga>,
    popular_seen: HashSet<String>,
    popular_expected: i32,
    latest: Buffer<SManga>,
    latest_seen: HashSet<String>,
    latest_expected: i32,
    search: Buffer<Illust>,
    search_spec: SearchSpec,
    search_key: Option<String>,
    search_predicates: Predicates,
    search_expected: i32,
    user: Buffer<SManga>,
    user_key: Option<String>,
    user_expected: i32,
}

static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct Pixiv {
    info: SourceInfo,
    net: Net,
    lang: String,
    _now: Clock,
    prefs: Mutex<HashMap<String, String>>,
    illust_cache: Mutex<HashMap<String, Option<Illust>>>,
    user_cache: Mutex<HashMap<String, Option<UserInfo>>>,
    series_cache: Mutex<HashMap<String, Option<Vec<Illust>>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[must_use]
pub fn encode_query_component(raw: &str) -> String {
    const ENCODED: &str = " \"':;<=>@[]^`{}|/\\?#&!$(),~";
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if !(0x20..0x7f).contains(&byte) || ENCODED.as_bytes().contains(&byte) {
            use std::fmt::Write as _;
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

impl Pixiv {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = match lang {
            "en" => 4_964_829_535_501_435_742,
            "ja" => 2_134_233_417_037_741_790,
            "ko" => 5_123_765_142_540_943_901,
            "zh" => 6_934_645_150_441_404_855,
            _ => 7_732_030_561_788_182_970,
        };
        Self {
            info: SourceInfo {
                id,
                name: "Pixiv".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Pixiv ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            lang: lang.to_owned(),
            _now: now,
            prefs: Mutex::new(HashMap::new()),
            illust_cache: Mutex::new(HashMap::new()),
            user_cache: Mutex::new(HashMap::new()),
            series_cache: Mutex::new(HashMap::new()),
        }
    }

    fn image_quality(&self) -> String {
        lock(&self.prefs)
            .get(PREF_IMAGE_QUALITY)
            .map_or_else(|| DEFAULT_IMAGE_QUALITY.to_owned(), Clone::clone)
    }

    fn api_url(&self, path: &str) -> String {
        format!(
            "{BASE_URL}{path}{}lang={}",
            if path.contains('?') { "&" } else { "?" },
            self.lang
        )
    }

    async fn api_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Accept", "application/json"))
            .await?;
        let api: ApiResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if api.error {
            return Err(SourceError::Other(api.message.unwrap_or_default()));
        }
        let body = api
            .body
            .ok_or_else(|| SourceError::Other("missing response body".to_owned()))?;
        serde_json::from_value(body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn illust_cached(&self, illust_id: &str) -> Option<Illust> {
        if let Some(hit) = lock(&self.illust_cache).get(illust_id) {
            return hit.clone();
        }
        let url = self.api_url(&format!("/touch/ajax/illust/details?illust_id={illust_id}"));
        let result = self
            .api_json::<IllustDetails>(&url)
            .await
            .ok()
            .and_then(|details| details.illust_details);
        lock(&self.illust_cache).insert(illust_id.to_owned(), result.clone());
        result
    }

    async fn user_cached(&self, user_id: &str) -> Option<UserInfo> {
        if let Some(hit) = lock(&self.user_cache).get(user_id) {
            return hit.clone();
        }
        let url = self.api_url(&format!("/ajax/user/{user_id}?full=1"));
        let result = self.api_json::<UserInfo>(&url).await.ok();
        lock(&self.user_cache).insert(user_id.to_owned(), result.clone());
        result
    }

    async fn series_illusts_cached(&self, series_id: &str) -> Option<Vec<Illust>> {
        if let Some(hit) = lock(&self.series_cache).get(series_id) {
            return hit.clone();
        }
        let mut last_order = 0i64;
        let mut illusts = Vec::new();
        loop {
            let url = format!(
                "{}&last_order={last_order}",
                self.api_url(&format!("/touch/ajax/illust/series_content/{series_id}"))
            );
            let Ok(contents) = self.api_json::<SeriesContents>(&url).await else {
                lock(&self.series_cache).insert(series_id.to_owned(), None);
                return None;
            };
            let contents = contents.series_contents.unwrap_or_default();
            if contents.is_empty() {
                break;
            }
            last_order += i64::try_from(contents.len()).unwrap_or(i64::MAX);
            illusts.extend(contents);
        }
        lock(&self.series_cache).insert(series_id.to_owned(), Some(illusts.clone()));
        Some(illusts)
    }

    async fn target_manga(&self, target: &Target) -> Result<Option<SManga>, SourceError> {
        match target {
            Target::Illustration(illust_id) => {
                let Some(illust) = self.illust_cached(illust_id).await else {
                    return Ok(None);
                };
                illust_to_manga(&illust).map(Some)
            }
            Target::Series { series_id, .. } => {
                let url = self.api_url(&format!("/touch/ajax/illust/series/{series_id}"));
                let Ok(details) = self.api_json::<SeriesDetails>(&url).await else {
                    return Ok(None);
                };
                let Some(series) = details.series else {
                    return Ok(None);
                };
                series_to_manga(&series).map(Some)
            }
            Target::User(user_id) => {
                let user = self.user_cached(user_id).await;
                Ok(Some(SManga {
                    url: format!("/users/{user_id}"),
                    title: Some(
                        user.as_ref()
                            .map_or_else(|| format!("User {user_id}"), |user| user.name.clone()),
                    ),
                    thumbnail_url: user.and_then(|user| user.image_big),
                    ..SManga::default()
                }))
            }
        }
    }

    fn search_spec(query: &str, state: &FilterState) -> SearchSpec {
        let word = if query.is_empty() {
            if state.tags.trim().is_empty() {
                "漫画".to_owned()
            } else {
                state.tags.clone()
            }
        } else {
            query.to_owned()
        };
        let mode = if query.is_empty() {
            state.search_mode()
        } else {
            "s_tc"
        };
        SearchSpec {
            word,
            mode: mode.to_owned(),
            kind: state.kind().map(str::to_owned),
            order: state.order().map(str::to_owned),
            rating: state.rating().map(str::to_owned),
            date_before: non_blank(&state.date_before),
            date_after: non_blank(&state.date_after),
        }
    }

    async fn search_page(&self, page: i32) -> Result<Option<Vec<Illust>>, SourceError> {
        let spec = lock(&SESSIONS)
            .get(&self.lang)
            .map_or_else(SearchSpec::default, |session| session.search_spec.clone());
        let mut url = self.api_url("/touch/ajax/search/illusts");
        url.push_str("&word=");
        url.push_str(&encode_query_component(&spec.word));
        url.push_str("&s_mode=");
        url.push_str(&spec.mode);
        if let Some(kind) = &spec.kind {
            url.push_str("&type=");
            url.push_str(kind);
        }
        if let Some(order) = &spec.order {
            url.push_str("&order=");
            url.push_str(order);
        }
        if let Some(rating) = &spec.rating {
            url.push_str("&mode=");
            url.push_str(rating);
        }
        if let Some(date) = &spec.date_before {
            url.push_str("&ecd=");
            url.push_str(date);
        }
        if let Some(date) = &spec.date_after {
            url.push_str("&scd=");
            url.push_str(date);
        }
        let _formatted = write!(url, "&p={page}");
        let results: Results = self.api_json(&url).await?;
        Ok(results.illusts.filter(|illusts| !illusts.is_empty()))
    }

    async fn popular_page(&self, page: i32) -> Result<Option<Vec<Illust>>, SourceError> {
        let url = format!(
            "{}&page={page}",
            self.api_url("/touch/ajax/ranking/illust?mode=daily&type=manga")
        );
        let rankings: Rankings = self.api_json(&url).await?;
        let entries = rankings
            .ranking
            .ok_or_else(|| SourceError::Other("missing ranking".to_owned()))?;
        if entries.is_empty() {
            return Ok(None);
        }
        let mut details_url = self.api_url("/touch/ajax/illust/details/many");
        for entry in &entries {
            let id = entry
                .illust_id
                .as_deref()
                .ok_or_else(|| SourceError::Other("ranking entry without id".to_owned()))?;
            details_url.push_str("&illust_ids[]=");
            details_url.push_str(id);
        }
        let details: IllustsDetails = self.api_json(&details_url).await?;
        let illusts = details
            .illust_details
            .ok_or_else(|| SourceError::Other("missing illust details".to_owned()))?;
        Ok(Some(illusts))
    }

    async fn latest_page(&self, page: i32) -> Result<Option<Vec<Illust>>, SourceError> {
        let url = format!("{}&p={page}", self.api_url("/touch/ajax/latest?type=manga"));
        let results: Results = self.api_json(&url).await?;
        Ok(results.illusts.filter(|illusts| !illusts.is_empty()))
    }

    async fn user_page(&self, nick: &str, page: i32) -> Result<Option<Vec<SManga>>, SourceError> {
        let mut url = format!("{BASE_URL}/search/users?s_mode=s_usr&nick=");
        url.push_str(&encode_query_component(nick));
        let _formatted = write!(url, "&i=1&comment=&p={page}");
        let response = self
            .net
            .send(Request::get(url).header("User-Agent", DESKTOP_USER_AGENT))
            .await?;
        let doc = scraper_free_next_data(&response.text());
        let Some(next) = doc else {
            return Ok(None);
        };
        let next: NextData =
            serde_json::from_str(&next).map_err(|error| SourceError::Other(error.to_string()))?;
        let props = next.props.page_props;
        if props.user_ids.is_empty() {
            return Ok(None);
        }
        let users = props.user_data.map_or_else(HashMap::new, |data| data.users);
        let mangas = props
            .user_ids
            .iter()
            .map(|user_id| {
                let user = users.get(&user_id.to_string());
                SManga {
                    url: format!("/users/{user_id}"),
                    title: Some(
                        user.map_or_else(|| format!("User {user_id}"), |user| user.name.clone()),
                    ),
                    thumbnail_url: user.and_then(|user| user.image_big.clone()),
                    ..SManga::default()
                }
            })
            .collect();
        Ok(Some(mangas))
    }

    async fn take_popular(&self, count: usize) -> Result<Vec<SManga>, SourceError> {
        let mut out = Vec::new();
        loop {
            let next = {
                let mut sessions = lock(&SESSIONS);
                let session = sessions.entry(self.lang.clone()).or_default();
                let buffer = &mut session.popular;
                while out.len() < count {
                    let Some(item) = buffer.items.pop_front() else {
                        break;
                    };
                    out.push(item);
                }
                let result = if out.len() >= count || buffer.done {
                    None
                } else {
                    let page = buffer.page;
                    buffer.page += 1;
                    Some(page)
                };
                drop(sessions);
                result
            };
            let Some(page) = next else {
                return Ok(out);
            };
            let illusts = self.popular_page(page).await?;
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            match illusts {
                None => session.popular.done = true,
                Some(illusts) => {
                    let mangas = illusts
                        .iter()
                        .filter_map(|illust| illust_to_manga(illust).ok())
                        .filter(|manga| session.popular_seen.insert(manga.url.clone()));
                    session.popular.items.extend(mangas);
                }
            }
            drop(sessions);
        }
    }

    async fn take_latest(&self, count: usize) -> Result<Vec<SManga>, SourceError> {
        let mut out = Vec::new();
        loop {
            let next = {
                let mut sessions = lock(&SESSIONS);
                let session = sessions.entry(self.lang.clone()).or_default();
                let buffer = &mut session.latest;
                while out.len() < count {
                    let Some(item) = buffer.items.pop_front() else {
                        break;
                    };
                    out.push(item);
                }
                let result = if out.len() >= count || buffer.done {
                    None
                } else {
                    let page = buffer.page;
                    buffer.page += 1;
                    Some(page)
                };
                drop(sessions);
                result
            };
            let Some(page) = next else {
                return Ok(out);
            };
            let illusts = self.latest_page(page).await?;
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            match illusts {
                None => session.latest.done = true,
                Some(illusts) => {
                    let mangas = illusts
                        .iter()
                        .filter(|illust| illust.is_ad_container != Some(1))
                        .filter_map(|illust| illust_to_manga(illust).ok())
                        .filter(|manga| session.latest_seen.insert(manga.url.clone()));
                    session.latest.items.extend(mangas);
                }
            }
            drop(sessions);
        }
    }

    async fn take_search(&self, count: usize) -> Result<Vec<Illust>, SourceError> {
        let mut out = Vec::new();
        loop {
            let next = {
                let mut sessions = lock(&SESSIONS);
                let session = sessions.entry(self.lang.clone()).or_default();
                let buffer = &mut session.search;
                while out.len() < count {
                    let Some(item) = buffer.items.pop_front() else {
                        break;
                    };
                    out.push(item);
                }
                let result = if out.len() >= count || buffer.done {
                    None
                } else {
                    let page = buffer.page;
                    buffer.page += 1;
                    Some(page)
                };
                drop(sessions);
                result
            };
            let Some(page) = next else {
                return Ok(out);
            };
            let illusts = self.search_page(page).await?;
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            match illusts {
                None => session.search.done = true,
                Some(illusts) => {
                    let filtered = illusts.into_iter().filter(|illust| {
                        illust.is_ad_container != Some(1) && illust.kind.as_deref() != Some("2")
                    });
                    session.search.items.extend(filtered);
                }
            }
            drop(sessions);
        }
    }

    async fn take_user(&self, count: usize, nick: &str) -> Result<Vec<SManga>, SourceError> {
        let mut out = Vec::new();
        loop {
            let next = {
                let mut sessions = lock(&SESSIONS);
                let session = sessions.entry(self.lang.clone()).or_default();
                let buffer = &mut session.user;
                while out.len() < count {
                    let Some(item) = buffer.items.pop_front() else {
                        break;
                    };
                    out.push(item);
                }
                let result = if out.len() >= count || buffer.done {
                    None
                } else {
                    let page = buffer.page;
                    buffer.page += 1;
                    Some(page)
                };
                drop(sessions);
                result
            };
            let Some(page) = next else {
                return Ok(out);
            };
            let mangas = self.user_page(nick, page).await?;
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            match mangas {
                None => session.user.done = true,
                Some(mangas) => session.user.items.extend(mangas),
            }
            drop(sessions);
        }
    }

    async fn fetch_with_adaptive_window(
        &self,
        predicates: &Predicates,
    ) -> Result<Vec<Illust>, SourceError> {
        let sample = self.take_search(RESULTS_PER_PAGE).await?;
        let sample_filtered = sample
            .iter()
            .filter(|illust| predicates.matches(illust))
            .count();
        let hit_rate = if sample.is_empty() {
            0.0
        } else {
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "hit rate only steers the window"
            )]
            let rate = sample_filtered as f64 / sample.len() as f64;
            rate
        };
        let estimated = if hit_rate > 0.0 {
            #[expect(clippy::cast_precision_loss, reason = "target result count is small")]
            #[expect(clippy::cast_possible_truncation, reason = "window size stays small")]
            #[expect(
                clippy::as_conversions,
                clippy::cast_sign_loss,
                reason = "hit rate is positive"
            )]
            let window = (TARGET_RESULTS as f64 / hit_rate) as usize;
            window.clamp(RESULTS_PER_PAGE, MAX_WINDOW_SIZE)
        } else {
            MAX_WINDOW_SIZE
        };
        let remaining = estimated - RESULTS_PER_PAGE;
        let additional = if remaining > 0 {
            self.take_search(remaining).await?
        } else {
            Vec::new()
        };
        let mut all = sample;
        all.extend(additional);
        Ok(all
            .into_iter()
            .filter(|illust| predicates.matches(illust))
            .collect())
    }

    async fn user_search(&self, page: i32, state: &FilterState) -> Result<MangasPage, SourceError> {
        let nick = state.users.clone();
        {
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            if page == 1 || session.user_key.as_deref() != Some(nick.as_str()) {
                session.user = Buffer {
                    page: 1,
                    ..Buffer::default()
                };
                session.user_key = Some(nick.clone());
                session.user_expected = 2;
            } else if page == session.user_expected {
                session.user_expected += 1;
            } else {
                return Err(SourceError::Other(format!("unexpected page {page}")));
            }
            drop(sessions);
        }
        let mangas = self.take_user(TARGET_RESULTS, &nick).await?;
        Ok(MangasPage {
            has_next_page: !mangas.is_empty(),
            mangas,
        })
    }

    async fn update_details(&self, manga: SManga, target: &Target) -> Result<SManga, SourceError> {
        let mut manga = manga;
        match target {
            Target::User(user_id) => {
                let user = self.user_cached(user_id).await;
                if let Some(user) = user {
                    manga.title = Some(user.name.clone());
                    manga.author = Some(user.name.clone());
                    manga.artist = Some(user.name);
                    if let Some(comment) = user.comment {
                        manga.description = Some(comment);
                    }
                    if let Some(image) = user.image_big {
                        manga.thumbnail_url = Some(image);
                    }
                }
            }
            Target::Series { series_id, .. } => {
                let url = self.api_url(&format!("/touch/ajax/illust/series/{series_id}"));
                let series = self
                    .api_json::<SeriesDetails>(&url)
                    .await?
                    .series
                    .ok_or_else(|| SourceError::Other("missing series".to_owned()))?;
                let illusts = self
                    .series_illusts_cached(series_id)
                    .await
                    .ok_or_else(|| SourceError::Other("missing series contents".to_owned()))?;
                if let Some(title) = &series.title {
                    manga.title = Some(title.clone());
                }
                if let Some(caption) = &series.caption {
                    manga.description = Some(caption.clone());
                }
                if let Some(name) = illusts
                    .first()
                    .and_then(|illust| illust.author_details.as_ref())
                    .and_then(|author| author.user_name.clone())
                {
                    manga.artist = Some(name.clone());
                    manga.author = Some(name);
                }
                let mut tags: Vec<String> = Vec::new();
                for illust in &illusts {
                    if let Some(illust_tags) = &illust.tags {
                        for tag in illust_tags {
                            if !tags.contains(tag) {
                                tags.push(tag.clone());
                            }
                        }
                    }
                }
                if !tags.is_empty() {
                    manga.genre = Some(tags.join(", "));
                }
                let cover = string_of(series.cover_image.as_ref())
                    .or_else(|| illusts.first().and_then(|illust| illust.url.clone()));
                if let Some(cover) = cover {
                    manga.thumbnail_url = Some(cover);
                }
            }
            Target::Illustration(illust_id) => {
                let illust = self
                    .illust_cached(illust_id)
                    .await
                    .ok_or_else(|| SourceError::Other("missing illust".to_owned()))?;
                if let Some(title) = &illust.title {
                    manga.title = Some(title.clone());
                }
                if let Some(name) = illust
                    .author_details
                    .as_ref()
                    .and_then(|author| author.user_name.clone())
                {
                    manga.artist = Some(name.clone());
                    manga.author = Some(name);
                }
                if let Some(comment) = &illust.comment {
                    manga.description = Some(comment.clone());
                }
                if let Some(tags) = &illust.tags {
                    manga.genre = Some(tags.join(", "));
                }
                if let Some(url) = &illust.url {
                    manga.thumbnail_url = Some(url.clone());
                }
            }
        }
        manga.initialized = true;
        Ok(manga)
    }

    async fn chapter_list(&self, target: &Target) -> Result<Vec<SChapter>, SourceError> {
        let illusts = match target {
            Target::User(user_id, ..) => self.user_illusts(user_id, None).await?,
            Target::Series { series_id, .. } => self
                .series_illusts_cached(series_id)
                .await
                .ok_or_else(|| SourceError::Other("missing series contents".to_owned()))?,
            Target::Illustration(illust_id) => vec![
                self.illust_cached(illust_id)
                    .await
                    .ok_or_else(|| SourceError::Other("missing illust".to_owned()))?,
            ],
        };
        let total = illusts.len();
        Ok(illusts
            .iter()
            .enumerate()
            .map(|(index, illust)| SChapter {
                url: format!("/artworks/{}", illust.id.clone().unwrap_or_default()),
                name: illust.title.clone().unwrap_or_else(|| "(null)".to_owned()),
                date_upload: illust.upload_timestamp.unwrap_or(0) * 1000,
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "chapter_number is f32 (ADR-010)"
                )]
                chapter_number: (total - index) as f32,
                ..SChapter::default()
            })
            .collect())
    }

    async fn user_illusts(
        &self,
        user_id: &str,
        kind: Option<&str>,
    ) -> Result<Vec<Illust>, SourceError> {
        let mut illusts = Vec::new();
        let mut page = 1;
        loop {
            let mut url = self.api_url("/touch/ajax/user/illusts");
            if let Some(kind) = kind {
                url.push_str("&type=");
                url.push_str(kind);
            }
            url.push_str("&id=");
            url.push_str(&encode_query_component(user_id));
            let _formatted = write!(url, "&p={page}");
            let results: Results = self.api_json(&url).await?;
            let batch = results.illusts.unwrap_or_default();
            if batch.is_empty() {
                break;
            }
            illusts.extend(batch);
            page += 1;
        }
        Ok(illusts)
    }

    fn image_url_for(&self, urls: &PageUrls) -> Result<String, SourceError> {
        let quality = self.image_quality();
        let start = QUALITY_ORDER
            .iter()
            .position(|size| *size == quality)
            .unwrap_or(QUALITY_ORDER.len() - 1);
        QUALITY_ORDER
            .get(start..)
            .ok_or_else(|| SourceError::Other("invalid QUALITY_ORDER index".to_owned()))?
            .iter()
            .find_map(|size| match *size {
                "thumb_mini" => urls.thumb_mini.clone(),
                "small" => urls.small.clone(),
                "regular" => urls.regular.clone(),
                _ => urls.original.clone(),
            })
            .ok_or_else(|| SourceError::Other("no image url".to_owned()))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::ListPreference {
            key: Some(PREF_IMAGE_QUALITY.to_owned()),
            title: Some("Image quality".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.image_quality()),
            default: Some(DEFAULT_IMAGE_QUALITY.to_owned()),
            entries: vec![
                "Thumb Mini".to_owned(),
                "Small".to_owned(),
                "Regular".to_owned(),
                "Original".to_owned(),
            ],
            entry_values: QUALITY_ORDER
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
        }]
    }
}

fn non_blank(raw: &str) -> Option<String> {
    (!raw.trim().is_empty()).then(|| raw.to_owned())
}

fn illust_to_manga(illust: &Illust) -> Result<SManga, SourceError> {
    let thumbnail = illust.url.clone();
    let Some(series) = &illust.series else {
        return Ok(SManga {
            url: format!(
                "/artworks/{}",
                illust
                    .id
                    .as_deref()
                    .ok_or_else(|| SourceError::Other("illust without id".to_owned()))?
            ),
            title: Some(illust.title.clone().unwrap_or_else(|| "(null)".to_owned())),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    };
    let mut manga = search_series_to_manga(series, illust)?;
    manga.thumbnail_url = manga.thumbnail_url.or(thumbnail);
    Ok(manga)
}

fn search_series_to_manga(
    series: &dto::SearchSeries,
    illust: &Illust,
) -> Result<SManga, SourceError> {
    let user_id = series
        .user_id
        .clone()
        .or_else(|| {
            illust
                .author_details
                .as_ref()
                .and_then(|author| author.user_id.clone())
        })
        .ok_or_else(|| SourceError::Other("series without a userId".to_owned()))?;
    Ok(SManga {
        url: format!(
            "/user/{user_id}/series/{}",
            series.id.clone().unwrap_or_default()
        ),
        title: Some(series.title.clone().unwrap_or_else(|| "(null)".to_owned())),
        thumbnail_url: string_of(series.cover_image.as_ref()),
        ..SManga::default()
    })
}

fn series_to_manga(series: &dto::Series) -> Result<SManga, SourceError> {
    let user_id = series
        .user_id
        .clone()
        .ok_or_else(|| SourceError::Other("series without a userId".to_owned()))?;
    Ok(SManga {
        url: format!(
            "/user/{user_id}/series/{}",
            series.id.clone().unwrap_or_default()
        ),
        title: Some(series.title.clone().unwrap_or_else(|| "(null)".to_owned())),
        thumbnail_url: string_of(series.cover_image.as_ref()),
        ..SManga::default()
    })
}

fn scraper_free_next_data(html: &str) -> Option<String> {
    let marker = "script id=\"__NEXT_DATA__\"";
    let start = html.find(marker)?;
    let content = &html[start + marker.len()..];
    let open = content.find('>')?;
    let rest = &content[open + 1..];
    let end = rest.find("</script>")?;
    Some(rest[..end].trim().to_owned())
}

#[async_trait]
impl Source for Pixiv {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filter_list())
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
            && let PrefValue::Text(value) = value
        {
            lock(&self.prefs).insert(PREF_IMAGE_QUALITY.to_owned(), value);
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            session.popular = Buffer {
                page: 1,
                ..Buffer::default()
            };
            session.popular_seen.clear();
            session.popular_expected = 2;
            drop(sessions);
        } else {
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            if page != session.popular_expected {
                return Err(SourceError::Other(format!("unexpected page {page}")));
            }
            session.popular_expected += 1;
            drop(sessions);
        }
        let mangas = self.take_popular(TARGET_RESULTS).await?;
        Ok(MangasPage {
            has_next_page: !mangas.is_empty(),
            mangas,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            session.latest = Buffer {
                page: 1,
                ..Buffer::default()
            };
            session.latest_seen.clear();
            session.latest_expected = 2;
            drop(sessions);
        } else {
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            if page != session.latest_expected {
                return Err(SourceError::Other(format!("unexpected page {page}")));
            }
            session.latest_expected += 1;
            drop(sessions);
        }
        let mangas = self.take_latest(TARGET_RESULTS).await?;
        Ok(MangasPage {
            has_next_page: !mangas.is_empty(),
            mangas,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(target) = Target::from_search_query(query) {
            let manga = self.target_manga(&target).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let state = FilterState::from_changes(filters);
        if !state.users.trim().is_empty() {
            return self.user_search(page, &state).await;
        }
        let key = state.key(query);
        let spec = Self::search_spec(query, &state);
        let predicates = {
            let mut sessions = lock(&SESSIONS);
            let session = sessions.entry(self.lang.clone()).or_default();
            if page == 1 || session.search_key.as_deref() != Some(key.as_str()) {
                session.search = Buffer {
                    page: 1,
                    ..Buffer::default()
                };
                session.search_spec = spec;
                session.search_key = Some(key);
                session.search_predicates = Predicates::from_state(&state);
                session.search_expected = 2;
            } else if page == session.search_expected {
                session.search_expected += 1;
            } else {
                return Err(SourceError::Other(format!("unexpected page {page}")));
            }
            let result = session.search_predicates.clone();
            drop(sessions);
            result
        };
        let illusts = if predicates.is_empty() {
            self.take_search(TARGET_RESULTS).await?
        } else {
            self.fetch_with_adaptive_window(&predicates).await?
        };
        let mut seen = HashSet::new();
        let mangas: Vec<SManga> = illusts
            .iter()
            .filter_map(|illust| illust_to_manga(illust).ok())
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            has_next_page: !mangas.is_empty(),
            mangas,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let Some(target) = Target::from_uri(&format!("{BASE_URL}{}", manga.url)) else {
            return Ok(MangaUpdate {
                manga,
                chapters: if fetch_chapters { Vec::new() } else { chapters },
                related: None,
            });
        };
        let updated_manga = if fetch_details {
            self.update_details(manga.clone(), &target).await?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.chapter_list(&target).await?
        } else {
            chapters
        };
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
        let manga_url = manga
            .and_then(|manga| Target::from_uri(&manga.url).and_then(|t| t.to_url()))
            .or_else(|| manga.map(|manga| format!("{BASE_URL}{}", manga.url)));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let illust_id = chapter.url.rsplit('/').next().unwrap_or_default();
        let url = self.api_url(&format!("/ajax/illust/{illust_id}/pages"));
        let pages: Vec<IllustPages> = self.api_json(&url).await?;
        let mut out = Vec::with_capacity(pages.len());
        for (index, page) in pages.iter().enumerate() {
            let urls = page
                .urls
                .as_ref()
                .ok_or_else(|| SourceError::Other("page without urls".to_owned()))?;
            out.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter.url.clone(),
                image_url: Some(self.image_url_for(urls)?),
                music_key: None,
            });
        }
        Ok(out)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Ok(page.url.clone()),
        }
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

const _: UpdateStrategy = UpdateStrategy::AlwaysUpdate;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query_components_like_okhttp() {
        assert_eq!(encode_query_component("love"), "love");
        assert_eq!(encode_query_component("漫画"), "%E6%BC%AB%E7%94%BB");
        assert_eq!(encode_query_component("a b"), "a%20b");
    }

    #[test]
    fn builds_api_urls_in_the_recorded_order() {
        let source = Pixiv::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.api_url("/touch/ajax/latest?type=manga"),
            "https://www.pixiv.net/touch/ajax/latest?type=manga&lang=en"
        );
        assert_eq!(
            source.api_url("/touch/ajax/illust/details/many"),
            "https://www.pixiv.net/touch/ajax/illust/details/many?lang=en"
        );
        let zh = Pixiv::new("zh-tw", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            zh.api_url("/ajax/illust/1/pages"),
            "https://www.pixiv.net/ajax/illust/1/pages?lang=zh-tw"
        );
    }

    #[test]
    fn reads_the_next_data_script() {
        let html = r#"<html><head><script id="__NEXT_DATA__" type="application/json">{"a":1}</script></head></html>"#;
        assert_eq!(scraper_free_next_data(html).as_deref(), Some(r#"{"a":1}"#));
        assert_eq!(scraper_free_next_data("<html></html>"), None);
    }

    #[test]
    fn picks_the_image_quality_in_order() {
        let source = Pixiv::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let urls = PageUrls {
            thumb_mini: Some("thumb".to_owned()),
            small: None,
            regular: Some("regular".to_owned()),
            original: Some("original".to_owned()),
        };
        assert_eq!(source.image_url_for(&urls).unwrap(), "original");
        lock(&source.prefs).insert(PREF_IMAGE_QUALITY.to_owned(), "small".to_owned());
        assert_eq!(source.image_url_for(&urls).unwrap(), "regular");
        lock(&source.prefs).insert(PREF_IMAGE_QUALITY.to_owned(), "thumb_mini".to_owned());
        assert_eq!(source.image_url_for(&urls).unwrap(), "thumb");
    }
}
