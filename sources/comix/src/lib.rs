mod apicore_key;
mod dto;
mod filters;
mod markdown;
mod site_key;
mod site_keys;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{Datelike, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ApiRefusal, ApiResponse, CHAPTER_DATA_VERSION_MEMO, CHAPTER_GROUP_ID_MEMO, CHAPTER_ID_MEMO,
    CHAPTER_LIST_BLOCKED_GROUPS_MEMO, CHAPTER_LIST_DEDUPLICATED_MEMO, CHAPTER_OFFICIAL_MEMO,
    CHAPTER_VOTES_MEMO, Chapter, ChapterItems, ChapterPagesResult, EncryptedBody, Manga,
    MangaItems, TagSearchResponse,
};
use crate::filters::{
    CONTENT_RATING_OPTIONS, GENRES, SearchFilterState, build_filter_list, preference_query_pairs,
};
use crate::site_key::SiteKey;
use crate::site_keys::SiteKeys;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 7_537_715_367_149_829_912;
const MIRRORS: &[(&str, &str); 2] = &[
    ("comix.to", "https://comix.to"),
    ("comix.ws", "https://comix.ws"),
];
const DEFAULT_CONTENT_RATING: &str = "suggestive";
const BROWSE_PAGE_LIMIT: i32 = 28;
const CHAPTER_PAGE_LIMIT: i32 = 100;
const BAD_GATEWAY_RETRY_MS: u64 = 5_000;
const ALT_HOSTS_FRAGMENT: &str = "alt=";
const CAPTCHA_REQUIRED: &str = "captcha_required";
const WAF_CHALLENGE_PATH: &str = "/@waf/challenge";
const WAF_ERROR: &str = "Open comix.to in a browser to pass the site's check";
const OFFICIAL_GROUP_ID: i64 = 10_702;
const CHAPTER_DATA_VERSION: i64 = 2;

const PREF_MIRROR: &str = "preferred_mirror";
const PREF_CONTENT_RATING: &str = "pref_content_rating";
const PREF_BLOCKED_GENRES: &str = "pref_blocked_genres";
const PREF_DEDUPLICATE_CHAPTERS: &str = "pref_deduplicate_chapters";
const PREF_BLOCKED_GROUPS: &str = "pref_scanlator_blacklist";

struct Prefs {
    mirror_index: usize,
    content_rating: String,
    blocked_genres: HashSet<String>,
    deduplicate_chapters: bool,
    blocked_groups_raw: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            mirror_index: 0,
            content_rating: DEFAULT_CONTENT_RATING.to_owned(),
            blocked_genres: HashSet::new(),
            deduplicate_chapters: false,
            blocked_groups_raw: String::new(),
        }
    }
}

impl Prefs {
    fn base_url(&self) -> &'static str {
        MIRRORS
            .get(self.mirror_index.min(MIRRORS.len() - 1))
            .map_or("https://comix.to", |(_, url)| *url)
    }

    fn blocked_groups(&self) -> HashSet<String> {
        self.blocked_groups_raw
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

pub struct Comix {
    info: SourceInfo,
    net: Net,
    now: Clock,
    site_keys: SiteKeys,
    prefs: Mutex<Prefs>,
    tag_id_cache: Mutex<HashMap<String, Vec<String>>>,
}

impl Comix {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        let base_url = MIRRORS[0].1;
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Comix".to_owned(),
                lang: "en".to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: "Comix (EN)".to_owned(),
                base_url: Some(base_url.to_owned()),
                home_url: Some(base_url.to_owned()),
            },
            net,
            now,
            site_keys: SiteKeys::new(),
            prefs: Mutex::new(Prefs::default()),
            tag_id_cache: Mutex::new(HashMap::new()),
        }
    }

    fn base_url(&self) -> &'static str {
        self.prefs
            .lock()
            .map_or(MIRRORS[0].1, |prefs| prefs.base_url())
    }

    fn base_url_parsed(&self) -> Result<Url, SourceError> {
        Url::parse(self.base_url()).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn manga_api_url(&self, manga: &SManga, suffix: Option<&str>) -> Result<Url, SourceError> {
        let mut url = self.api_url("manga")?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid api url".to_owned()))?;
            segments.push(Self::manga_hash(manga));
            if let Some(extra) = suffix {
                segments.push(extra);
            }
        }
        Ok(url)
    }

    fn api_url(&self, path: &str) -> Result<Url, SourceError> {
        Url::parse(&format!("{}/api/v1/{path}", self.base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn current_year(&self) -> i32 {
        let now_ms = (self.now)();
        Utc.timestamp_millis_opt(now_ms)
            .single()
            .map_or(2026, |dt| dt.year())
    }

    fn manga_hash(manga: &SManga) -> &str {
        let trimmed = manga.url.strip_prefix('/').unwrap_or(&manga.url);
        trimmed.split('-').next().unwrap_or(trimmed)
    }

    fn manga_web_url(&self, manga: &SManga) -> String {
        format!("{}/title{}", self.base_url(), manga.url)
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        format!("{}/{}", self.base_url(), chapter.url)
    }

    fn api_request(&self, url: &Url, from: &str) -> Request {
        let referer = if from.starts_with("http") {
            from.to_owned()
        } else {
            format!("{}{from}", self.base_url())
        };
        Request::get(url.as_str())
            .header("Accept", "application/json")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("X-Rt", "0")
            .header("Referer", referer)
    }

    async fn fetch_site_page(&self, url: String) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        if let Ok(parsed) = Url::parse(&response.url)
            && parsed.path() == WAF_CHALLENGE_PATH
        {
            return Err(SourceError::Other(WAF_ERROR.to_owned()));
        }
        Ok(response.text())
    }

    async fn current_key(&self) -> Result<SiteKey, SourceError> {
        let base_url = self.base_url();
        self.site_keys
            .current(base_url, |url| self.fetch_site_page(url))
            .await
    }

    async fn call_api(&self, url: &Url, from: &str) -> Result<(Response, SiteKey), SourceError> {
        let mut retried = false;
        loop {
            let key = self.current_key().await?;
            let mut signed = url.clone();
            signed.query_pairs_mut().append_pair("_", &key.sign(url));
            let response = self.net.send(self.api_request(&signed, from)).await?;
            if response.is_success() {
                self.site_keys
                    .note_build(response.header("x-build-id"))
                    .await;
                return Ok((response, key));
            }
            let refusal = if is_json_response(&response) {
                serde_json::from_slice::<ApiRefusal>(&response.body).ok()
            } else {
                None
            };
            if refusal.as_ref().and_then(|r| r.error.as_deref()) == Some(CAPTCHA_REQUIRED) {
                return Err(SourceError::Other(WAF_ERROR.to_owned()));
            }
            let is_key_refusal = refusal
                .as_ref()
                .and_then(ApiRefusal::code_str)
                .is_some_and(|code| code == "key_retired" || code == "invalid_token");
            if is_key_refusal && !retried {
                self.site_keys.on_key_retired().await;
                retried = true;
                continue;
            }
            if response.code == 502 && !retried {
                #[cfg(target_arch = "wasm32")]
                std::thread::sleep(Duration::from_millis(BAD_GATEWAY_RETRY_MS));
                #[cfg(not(target_arch = "wasm32"))]
                tokio::time::sleep(Duration::from_millis(BAD_GATEWAY_RETRY_MS)).await;
                retried = true;
                continue;
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
    }

    async fn read_api<T: DeserializeOwned>(&self, url: &Url, from: &str) -> Result<T, SourceError> {
        let (response, key) = self.call_api(url, from).await?;
        let text = match response.header("x-enc") {
            Some("2") => {
                let body: EncryptedBody = serde_json::from_slice(&response.body)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                let data = STANDARD
                    .decode(body.e.as_bytes())
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                key.decrypt(&data)?
            }
            Some("3") => key.decrypt(&response.body)?,
            _ => response.text(),
        };
        serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_manga_list(&self, mut url: Url) -> Result<MangasPage, SourceError> {
        url.query_pairs_mut()
            .append_pair("limit", &BROWSE_PAGE_LIMIT.to_string());
        let resp: ApiResponse<MangaItems> = self.read_api(&url, "/browse").await?;
        let base_url = self.base_url_parsed()?;
        let mangas = resp
            .result
            .items
            .iter()
            .map(|item| item.to_basic_smanga(&base_url))
            .collect();
        let has_next_page = resp.result.meta.page < resp.result.meta.last_page;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_browse_list(&self, page: i32, order: &str) -> Result<MangasPage, SourceError> {
        let mut url = self.api_url("manga")?;
        let pref_pairs = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            preference_query_pairs(&prefs.content_rating, &prefs.blocked_genres)
        };
        {
            let mut query = url.query_pairs_mut();
            query.append_pair(&format!("order[{order}]"), "desc");
            query.append_pair("page", &page.to_string());
            for (k, v) in pref_pairs {
                query.append_pair(&k, &v);
            }
        }
        self.get_manga_list(url).await
    }

    async fn resolve_tag_ids(&self, kind: &str, name: &str) -> Result<Vec<String>, SourceError> {
        let cache_key = format!("{kind}\0{}", name.to_lowercase());
        if let Ok(cache) = self.tag_id_cache.lock()
            && let Some(ids) = cache.get(&cache_key)
        {
            return Ok(ids.clone());
        }
        let mut url = self.api_url("tags/search")?;
        url.query_pairs_mut()
            .append_pair("type", kind)
            .append_pair("q", name)
            .append_pair("limit", "20");
        let response = self
            .net
            .send(self.api_request(&url, "/browse"))
            .await?
            .success()?;
        let parsed: TagSearchResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if parsed.result.is_empty() {
            return Err(SourceError::Other(format!("No {kind} named \"{name}\"")));
        }
        let exact: Vec<String> = parsed
            .result
            .iter()
            .filter(|hit| hit.label.eq_ignore_ascii_case(name))
            .map(|hit| hit.id.to_string())
            .collect();
        let ids = if exact.is_empty() {
            parsed.result.iter().map(|hit| hit.id.to_string()).collect()
        } else {
            exact
        };
        if let Ok(mut cache) = self.tag_id_cache.lock() {
            cache.insert(cache_key, ids.clone());
        }
        Ok(ids)
    }

    async fn resolve_tag_ids_for_names(
        &self,
        kind: &str,
        names: &[String],
    ) -> Result<Vec<String>, SourceError> {
        let mut out = Vec::new();
        for name in names {
            out.extend(self.resolve_tag_ids(kind, name).await?);
        }
        Ok(out)
    }

    async fn get_manga_detail(&self, manga: &SManga) -> Result<Manga, SourceError> {
        let url = self.manga_api_url(manga, None)?;
        let resp: ApiResponse<Manga> = self.read_api(&url, &self.manga_web_url(manga)).await?;
        Ok(resp.result)
    }

    async fn get_chapter_page(
        &self,
        manga: &SManga,
        page: i32,
    ) -> Result<ChapterItems, SourceError> {
        let mut url = self.manga_api_url(manga, Some("chapters"))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("limit", &CHAPTER_PAGE_LIMIT.to_string())
            .append_pair("order[number]", "desc")
            .append_pair("v", "0")
            .append_pair("w", "0");
        let resp: ApiResponse<ChapterItems> =
            self.read_api(&url, &self.manga_web_url(manga)).await?;
        Ok(resp.result)
    }

    async fn get_chapter_list(
        &self,
        manga: &SManga,
        known_ids: &HashSet<i64>,
    ) -> Result<Vec<Chapter>, SourceError> {
        let first = self.get_chapter_page(manga, 1).await?;
        let last_page = first.meta.last_page;
        if first.items.iter().any(|ch| known_ids.contains(&ch.id)) || last_page <= 1 {
            return Ok(first.items);
        }
        let mut chapters = first.items;
        for page in 2..=last_page {
            let items = self.get_chapter_page(manga, page).await?.items;
            let hit_known = items.iter().any(|ch| known_ids.contains(&ch.id));
            chapters.extend(items);
            if hit_known {
                break;
            }
        }
        Ok(chapters)
    }

    async fn update_chapters(
        &self,
        manga: &SManga,
        chapters: &[SChapter],
    ) -> Result<Vec<SChapter>, SourceError> {
        let (deduplicate, blocked_groups) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (prefs.deduplicate_chapters, prefs.blocked_groups())
        };
        let mut sorted_groups: Vec<&str> = blocked_groups.iter().map(String::as_str).collect();
        sorted_groups.sort_unstable();
        let blocked_sig = sorted_groups.join(",");

        let list_memo = chapters
            .first()
            .filter(|ch| ch.memo.get(CHAPTER_LIST_DEDUPLICATED_MEMO).is_some())
            .map_or(&manga.memo, |ch| &ch.memo);
        let fetch_until_known = list_memo
            .get(CHAPTER_LIST_DEDUPLICATED_MEMO)
            .and_then(Value::as_bool)
            == Some(deduplicate)
            && list_memo
                .get(CHAPTER_LIST_BLOCKED_GROUPS_MEMO)
                .and_then(Value::as_str)
                == Some(blocked_sig.as_str())
            && list_memo
                .get(CHAPTER_DATA_VERSION_MEMO)
                .and_then(Value::as_i64)
                == Some(CHAPTER_DATA_VERSION);

        let known_ids: HashSet<i64> = if fetch_until_known {
            chapters
                .iter()
                .filter_map(|ch| chapter_id(ch, self.base_url()))
                .collect()
        } else {
            HashSet::new()
        };
        let known_dates: HashMap<i64, i64> = chapters
            .iter()
            .filter_map(|ch| {
                let id = chapter_id(ch, self.base_url())?;
                (ch.date_upload > 0).then_some((id, ch.date_upload))
            })
            .collect();

        let now_ms = (self.now)();
        let mut fetched: Vec<SChapter> = self
            .get_chapter_list(manga, &known_ids)
            .await?
            .iter()
            .map(|ch| {
                let mut sch = ch.to_schapter(now_ms);
                if let Some(id) = chapter_id(&sch, self.base_url())
                    && let Some(&date) = known_dates.get(&id)
                {
                    sch.date_upload = date;
                }
                sch
            })
            .collect();

        if fetch_until_known {
            fetched.extend(chapters.iter().cloned());
        }
        let mut selected = select_chapters(fetched, deduplicate, &blocked_groups, self.base_url());
        if let Some(first) = selected.first_mut() {
            first.memo.insert(
                CHAPTER_LIST_DEDUPLICATED_MEMO.to_owned(),
                Value::from(deduplicate),
            );
            first.memo.insert(
                CHAPTER_LIST_BLOCKED_GROUPS_MEMO.to_owned(),
                Value::from(blocked_sig),
            );
            first.memo.insert(
                CHAPTER_DATA_VERSION_MEMO.to_owned(),
                Value::from(CHAPTER_DATA_VERSION),
            );
        }
        Ok(selected)
    }
}

#[async_trait]
impl Source for Comix {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let (content_rating, blocked_genres) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (prefs.content_rating.clone(), prefs.blocked_genres.clone())
        };
        Ok(build_filter_list(
            &content_rating,
            &blocked_genres,
            self.current_year(),
        ))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self
            .prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
        let blocked_vec: Vec<String> = prefs.blocked_genres.iter().cloned().collect();
        Ok(vec![
            Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("Preferred Mirror".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.mirror_index.to_string()),
                default: Some("0".to_owned()),
                entries: MIRRORS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                entry_values: (0..MIRRORS.len()).map(|i| i.to_string()).collect(),
            },
            Preference::ListPreference {
                key: Some(PREF_CONTENT_RATING.to_owned()),
                title: Some("Content rating".to_owned()),
                summary: Some(
                    "Maximum content rating shown in popular, latest, and search results. The Content rating filter in search overrides this. Current: %s."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.content_rating.clone()),
                default: Some(DEFAULT_CONTENT_RATING.to_owned()),
                entries: CONTENT_RATING_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: CONTENT_RATING_OPTIONS
                    .iter()
                    .map(|(_, val)| (*val).to_owned())
                    .collect(),
            },
            Preference::MultiSelectListPreference {
                key: Some(PREF_BLOCKED_GENRES.to_owned()),
                title: Some("Blocked genres".to_owned()),
                summary: Some(
                    "Genres always excluded from results. The search filter can still include a blocked genre as a one-off override."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(blocked_vec),
                default: Some(Vec::new()),
                dialog_title: None,
                dialog_message: None,
                entries: GENRES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                entry_values: GENRES.iter().map(|(_, val)| (*val).to_owned()).collect(),
            },
            Preference::SwitchPreference {
                key: Some(PREF_DEDUPLICATE_CHAPTERS.to_owned()),
                title: Some("Deduplicate Chapters".to_owned()),
                summary: Some(
                    "Remove duplicate chapters from the chapter list.\nOfficial chapters (Comix-marked) are preferred, followed by the highest-voted or most recent."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.deduplicate_chapters),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(PREF_BLOCKED_GROUPS.to_owned()),
                title: Some("Blocked groups".to_owned()),
                summary: Some(
                    "Hide chapters from these groups. Comma-separated group names or group IDs (e.g., 'Violet Scans, 307')."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.blocked_groups_raw.clone()),
                default: Some(String::new()),
                dialog_title: Some("Blocked groups".to_owned()),
                dialog_message: None,
                text: None,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            match (position, value) {
                (0, PrefValue::Text(val)) => {
                    prefs.mirror_index = val.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
                }
                (1, PrefValue::Text(val)) => prefs.content_rating = val,
                (2, PrefValue::Multi(vals)) => {
                    prefs.blocked_genres = vals.into_iter().collect();
                }
                (3, PrefValue::Bool(val)) => prefs.deduplicate_chapters = val,
                (4, PrefValue::Text(val)) => prefs.blocked_groups_raw = val,
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_browse_list(page, "score").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_browse_list(page, "chapter_updated_at").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (content_rating, blocked_genres) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (prefs.content_rating.clone(), prefs.blocked_genres.clone())
        };
        let current_year = self.current_year();
        let state = SearchFilterState::from_changes(
            &content_rating,
            &blocked_genres,
            current_year,
            filters,
        );

        let author_ids = self
            .resolve_tag_ids_for_names("author", &split_names(&state.author))
            .await?;
        let artist_ids = self
            .resolve_tag_ids_for_names("artist", &split_names(&state.artist))
            .await?;
        let (included_tags, excluded_tags): (Vec<String>, Vec<String>) = split_names(&state.tags)
            .into_iter()
            .partition(|name| !name.starts_with('-'));
        let excluded_clean: Vec<String> = excluded_tags
            .into_iter()
            .map(|t| t.strip_prefix('-').unwrap_or(&t).trim().to_owned())
            .filter(|t| !t.is_empty())
            .collect();
        let tag_ids = self
            .resolve_tag_ids_for_names("tag", &included_tags)
            .await?;
        let excluded_tag_ids = self
            .resolve_tag_ids_for_names("tag", &excluded_clean)
            .await?;

        let has_extra_terms = !tag_ids.is_empty() || !excluded_tag_ids.is_empty();
        let filter_pairs = state.to_query_pairs(query, current_year, has_extra_terms)?;

        let mut url = self.api_url("manga")?;
        {
            let mut qp = url.query_pairs_mut();
            for (k, v) in filter_pairs {
                qp.append_pair(&k, &v);
            }
            for id in author_ids {
                qp.append_pair("authors[]", &id);
            }
            for id in artist_ids {
                qp.append_pair("artists[]", &id);
            }
            for id in tag_ids {
                qp.append_pair("genres_in[]", &id);
            }
            for id in excluded_tag_ids {
                qp.append_pair("genres_ex[]", &id);
            }
            if !query.trim().is_empty() {
                qp.append_pair("keyword", query.trim());
            }
            qp.append_pair("page", &page.to_string());
        }
        self.get_manga_list(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base_url = self.base_url_parsed()?;
        let updated_manga = if fetch_details {
            self.get_manga_detail(&manga).await?.to_smanga(&base_url)
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.update_chapters(&manga, &chapters).await?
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
        let manga_url = manga.map(|m| self.manga_web_url(m));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(self.chapter_web_url(ch)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter_id(chapter, self.base_url())
            .ok_or_else(|| SourceError::Other("Could not find the chapter id".to_owned()))?;
        let mut url = self.api_url(&format!("chapters/{id}"))?;
        url.query_pairs_mut()
            .append_pair("v", "0")
            .append_pair("w", "0");
        let resp: ApiResponse<ChapterPagesResult> =
            self.read_api(&url, &self.chapter_web_url(chapter)).await?;
        let pages = resp.result.pages;
        let mut out = Vec::with_capacity(pages.items.len());
        for (index, item) in pages.items.iter().enumerate() {
            let mut image_url =
                Url::parse(&item.url).map_err(|error| SourceError::Other(error.to_string()))?;
            if let Some(host) = image_url.host_str() {
                let alt_hosts = pages.alt_hosts(host, index);
                if !alt_hosts.is_empty() {
                    image_url.set_fragment(Some(&format!(
                        "{ALT_HOSTS_FRAGMENT}{}",
                        alt_hosts.join(",")
                    )));
                }
            }
            out.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_string()),
                music_key: None,
            });
        }
        Ok(out)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
        let clean_url = url.split('#').next().unwrap_or(&url);
        let fetched = self
            .net
            .send(Request::get(clean_url))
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

fn is_json_response(response: &Response) -> bool {
    response
        .header("content-type")
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("json"))
}

fn split_names(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn chapter_id(chapter: &SChapter, base_url: &str) -> Option<i64> {
    if let Some(id) = chapter.memo.get(CHAPTER_ID_MEMO).and_then(Value::as_i64) {
        return Some(id);
    }
    let full = format!("{base_url}/{}", chapter.url);
    let url = Url::parse(&full).ok()?;
    let last = url.path_segments()?.next_back()?;
    last.split("-chapter-").next()?.parse::<i64>().ok()
}

fn chapter_votes(chapter: &SChapter) -> i64 {
    chapter
        .memo
        .get(CHAPTER_VOTES_MEMO)
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

fn chapter_is_official(chapter: &SChapter) -> bool {
    chapter
        .memo
        .get(CHAPTER_OFFICIAL_MEMO)
        .and_then(Value::as_bool)
        == Some(true)
}

fn chapter_group_id(chapter: &SChapter) -> Option<i64> {
    chapter
        .memo
        .get(CHAPTER_GROUP_ID_MEMO)
        .and_then(Value::as_i64)
}

fn select_chapters(
    all_chapters: Vec<SChapter>,
    should_deduplicate: bool,
    blocked_groups: &HashSet<String>,
    base_url: &str,
) -> Vec<SChapter> {
    let mut seen_urls = HashSet::new();
    let unique: Vec<SChapter> = all_chapters
        .into_iter()
        .filter(|ch| seen_urls.insert(ch.url.clone()))
        .collect();

    let filtered: Vec<SChapter> = if blocked_groups.is_empty() {
        unique
    } else {
        unique
            .into_iter()
            .filter(|ch| {
                let scanlator = ch
                    .scanlator
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                let group_str = chapter_group_id(ch).map(|id| id.to_string());
                !blocked_groups.contains(&scanlator)
                    && !group_str.is_some_and(|g| blocked_groups.contains(&g))
            })
            .collect()
    };

    let mut final_chapters = if should_deduplicate {
        deduplicate_chapters(filtered, base_url)
    } else {
        filtered
    };
    final_chapters.sort_by(|a, b| precise_number(b).total_cmp(&precise_number(a)));
    final_chapters
}

fn precise_number(chapter: &SChapter) -> f64 {
    chapter
        .number
        .as_deref()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| f64::from(chapter.chapter_number))
}
fn deduplicate_chapters(items: Vec<SChapter>, base_url: &str) -> Vec<SChapter> {
    let mut order: Vec<u64> = Vec::new();
    let mut map: HashMap<u64, SChapter> = HashMap::new();
    for ch in items {
        let key = precise_number(&ch).to_bits();
        match map.get(&key) {
            None => {
                order.push(key);
                map.insert(key, ch);
            }
            Some(current) => {
                if is_better_chapter(&ch, current, base_url) {
                    map.insert(key, ch);
                }
            }
        }
    }
    order.into_iter().filter_map(|k| map.remove(&k)).collect()
}

fn is_better_chapter(candidate: &SChapter, current: &SChapter, base_url: &str) -> bool {
    let new_official = chapter_is_official(candidate);
    let cur_official = chapter_is_official(current);
    if new_official != cur_official {
        return new_official;
    }
    let new_official_group = chapter_group_id(candidate) == Some(OFFICIAL_GROUP_ID);
    let cur_official_group = chapter_group_id(current) == Some(OFFICIAL_GROUP_ID);
    if new_official_group != cur_official_group {
        return new_official_group;
    }
    let new_votes = chapter_votes(candidate);
    let cur_votes = chapter_votes(current);
    if new_votes != cur_votes {
        return new_votes > cur_votes;
    }
    chapter_id(candidate, base_url).unwrap_or(0) > chapter_id(current, base_url).unwrap_or(0)
}
