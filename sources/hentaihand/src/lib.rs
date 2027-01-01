use std::collections::{HashMap, VecDeque};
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

use crate::dto::{
    ChapterDto, IdDto, LoginRequestDto, LoginResponseDto, MangaDto, PageListResponseDto,
    ResponseDto,
};
use crate::filters::{
    ATTRIBUTE_PAIRS, DURATION_PAIRS, LOOKUP_FILTERS, ORDER_PAIRS, SORT_PAIRS, STATUS_PAIRS,
    SearchFilters, build_filter_list,
};
use crate::sites::Site;

mod dto;
mod filters;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

const USERNAME_KEY: &str = "Username";
const PASSWORD_KEY: &str = "Password";
const QUERY_LOOKUP_URIS: &[&str] = &["tags", "artists", "characters"];

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

struct AuthState {
    username: String,
    password: String,
    token: String,
}

struct Caches {
    filter_ids: HashMap<String, i32>,
    query_ids: VecDeque<(String, Option<(String, i32)>)>,
}

pub struct HentaiHand {
    info: SourceInfo,
    site: Site,
    net: Net,
    now: Clock,
    auth: Mutex<AuthState>,
    caches: Mutex<Caches>,
}

impl HentaiHand {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let display_name = format!("{} ({})", config.name, config.lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: config.id,
                name: config.name.clone(),
                lang: config.lang.clone(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(config.base_url.clone()),
                home_url: Some(config.base_url.clone()),
            },
            site: config,
            net,
            now,
            auth: Mutex::new(AuthState {
                username: String::new(),
                password: String::new(),
                token: String::new(),
            }),
            caches: Mutex::new(Caches {
                filter_ids: HashMap::new(),
                query_ids: VecDeque::new(),
            }),
        }
    }

    fn append_lang_params(&self, url: &mut Url) {
        let mut pairs = url.query_pairs_mut();
        for (idx, lang_id) in self.site.hh_lang_id.iter().enumerate() {
            let neg = -i64::try_from(idx).unwrap_or(0) - 1;
            pairs.append_pair(&format!("languages[{neg}]"), &lang_id.to_string());
        }
    }

    async fn ensure_token(&self) -> Result<Option<String>, SourceError> {
        let (username, password, token) = {
            let guard = self
                .auth
                .lock()
                .map_err(|_error| SourceError::Other("auth lock poisoned".to_owned()))?;
            (
                guard.username.clone(),
                guard.password.clone(),
                guard.token.clone(),
            )
        };
        if username.is_empty() || password.is_empty() {
            return Ok(None);
        }
        if !token.is_empty() {
            return Ok(Some(token));
        }
        let body = serde_json::to_vec(&LoginRequestDto {
            username: &username,
            password: &password,
            remember_me: true,
        })
        .map_err(|e| SourceError::Other(e.to_string()))?;
        let req = Request::post(format!("{}/api/login", self.site.base_url), body)
            .header("Origin", &self.site.base_url)
            .header("Content-Type", "application/json; charset=utf-8");
        let resp = self.net.send(req).await?;
        if resp.code == 401 {
            return Err(SourceError::Other(
                "Failed to login, check if username and password are correct".to_owned(),
            ));
        }
        let parsed: LoginResponseDto = serde_json::from_slice(&resp.body)
            .map_err(|_error| SourceError::Other("Cannot parse login response body".to_owned()))?;
        let new_token = parsed.auth.access_token;
        {
            let mut guard = self
                .auth
                .lock()
                .map_err(|_error| SourceError::Other("auth lock poisoned".to_owned()))?;
            guard.token.clone_from(&new_token);
        }
        Ok(Some(new_token))
    }

    async fn get_bytes(&self, url: String) -> Result<Vec<u8>, SourceError> {
        let mut req = Request::get(&url);
        if url.starts_with(&self.site.base_url)
            && let Some(token) = self.ensure_token().await?
        {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let response = self.net.send(req).await?.success()?;
        Ok(response.body)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let body = self.get_bytes(url).await?;
        serde_json::from_slice(&body).map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_mangas_page(&self, url: Url) -> Result<MangasPage, SourceError> {
        let resp: ResponseDto<Vec<MangaDto>> = self.get_json(url.into()).await?;
        let has_next_page = resp.next_page_url.as_deref().is_some_and(|s| !s.is_empty());
        let mangas = resp.data.iter().map(MangaDto::to_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn lookup_filter_id(
        &self,
        query: &str,
        uri: &str,
        exact_match_only: bool,
    ) -> Result<Option<i32>, SourceError> {
        let key = format!("{uri}:{query}");
        if !exact_match_only
            && let Ok(guard) = self.caches.lock()
            && let Some(&cached) = guard.filter_ids.get(&key)
        {
            return Ok(Some(cached));
        }
        let mut url = Url::parse(&format!("{}/api/{uri}", self.site.base_url))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut().append_pair("q", query);
        let resp: ResponseDto<Vec<IdDto>> = self.get_json(url.into()).await?;
        if resp.data.is_empty() {
            return Ok(None);
        }
        let exact = resp
            .data
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case(query))
            .map(|item| item.id);
        if exact_match_only {
            return Ok(exact);
        }
        let resolved = exact.or_else(|| resp.data.first().map(|item| item.id));
        if let Some(id) = resolved
            && let Ok(mut guard) = self.caches.lock()
        {
            guard.filter_ids.insert(key, id);
        }
        Ok(resolved)
    }

    async fn resolve_query_filter(&self, trimmed: &str) -> Option<(String, i32)> {
        let cache_key = trimmed.to_lowercase();
        if let Ok(mut guard) = self.caches.lock()
            && let Some(index) = guard
                .query_ids
                .iter()
                .position(|(key, _)| key == &cache_key)
            && let Some(cached) = guard.query_ids.remove(index)
        {
            let result = cached.1.clone();
            guard.query_ids.push_front(cached);
            return result;
        }
        let mut failed = false;
        let mut resolved = None;
        for &uri in QUERY_LOOKUP_URIS {
            match self.lookup_filter_id(trimmed, uri, true).await {
                Ok(Some(id)) => {
                    resolved = Some((uri.to_owned(), id));
                    break;
                }
                Ok(None) => {}
                Err(_) => failed = true,
            }
        }
        if !failed && let Ok(mut guard) = self.caches.lock() {
            guard.query_ids.retain(|(key, _)| key != &cache_key);
            guard.query_ids.push_front((cache_key, resolved.clone()));
            guard.query_ids.truncate(20);
        }
        resolved
    }
}

#[async_trait]
impl Source for HentaiHand {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let (username, password) = self
            .auth
            .lock()
            .map_or_default(|g| (g.username.clone(), g.password.clone()));
        Ok(vec![
            Preference::EditTextPreference {
                key: Some(USERNAME_KEY.to_owned()),
                title: Some(USERNAME_KEY.to_owned()),
                summary: Some(username.clone()),
                visible: true,
                enabled: true,
                current_value: Some(username),
                default: Some(String::new()),
                dialog_title: Some(USERNAME_KEY.to_owned()),
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PASSWORD_KEY.to_owned()),
                title: Some(PASSWORD_KEY.to_owned()),
                summary: Some(password.clone()),
                visible: true,
                enabled: true,
                current_value: Some(password),
                default: Some(String::new()),
                dialog_title: Some(PASSWORD_KEY.to_owned()),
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
        if let PrefValue::Text(val) = value {
            let mut guard = self
                .auth
                .lock()
                .map_err(|_error| SourceError::Other("auth lock poisoned".to_owned()))?;
            match position {
                0 => {
                    guard.username = val;
                    guard.token.clear();
                }
                1 => {
                    guard.password = val;
                    guard.token.clear();
                }
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/api/comics", self.site.base_url))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("sort", "popularity")
            .append_pair("order", "desc")
            .append_pair("duration", "all");
        self.append_lang_params(&mut url);
        self.fetch_mangas_page(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/api/comics", self.site.base_url))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("sort", "uploaded_at")
            .append_pair("order", "desc")
            .append_pair("duration", "all");
        self.append_lang_params(&mut url);
        self.fetch_mangas_page(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchFilters::from_changes(filters);
        let mut url = Url::parse(&format!("{}/api/comics", self.site.base_url))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());

        let trimmed = query.trim();
        let query_filter = if !trimmed.is_empty() && !state.has_lookup_state() {
            self.resolve_query_filter(trimmed).await
        } else {
            None
        };

        if let Some((uri, id)) = query_filter {
            url.query_pairs_mut()
                .append_pair(&format!("{uri}[0]"), &id.to_string());
        } else if !trimmed.is_empty() {
            url.query_pairs_mut().append_pair("q", query);
        }

        self.append_lang_params(&mut url);

        url.query_pairs_mut()
            .append_pair(
                "sort",
                SORT_PAIRS
                    .get(state.sort)
                    .ok_or_else(|| SourceError::Other("invalid SORT_PAIRS index".to_owned()))?
                    .1,
            )
            .append_pair(
                "order",
                ORDER_PAIRS
                    .get(state.order)
                    .ok_or_else(|| SourceError::Other("invalid ORDER_PAIRS index".to_owned()))?
                    .1,
            )
            .append_pair(
                "duration",
                DURATION_PAIRS
                    .get(state.duration)
                    .ok_or_else(|| SourceError::Other("invalid DURATION_PAIRS index".to_owned()))?
                    .1,
            );

        for (idx, (_, uri, singular)) in LOOKUP_FILTERS.iter().enumerate() {
            let mut resolved = Vec::new();
            for term in state
                .lookups
                .get(idx)
                .ok_or_else(|| SourceError::Other("invalid lookups index".to_owned()))?
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let id = self
                    .lookup_filter_id(term, uri, false)
                    .await?
                    .ok_or_else(|| {
                        SourceError::Other(format!("No {singular} \"{term}\" was found"))
                    })?;
                resolved.push(id);
            }
            for (pos, id) in resolved.into_iter().enumerate() {
                if !(*uri == "languages" && self.site.hh_lang_id.contains(&id)) {
                    url.query_pairs_mut()
                        .append_pair(&format!("{uri}[{pos}]"), &id.to_string());
                }
            }
        }

        for (idx, (_, value)) in ATTRIBUTE_PAIRS.iter().enumerate() {
            if *state
                .attributes
                .get(idx)
                .ok_or_else(|| SourceError::Other("invalid attributes index".to_owned()))?
            {
                url.query_pairs_mut().append_pair("attributes", value);
            }
        }
        for (idx, (_, value)) in STATUS_PAIRS.iter().enumerate() {
            if *state
                .statuses
                .get(idx)
                .ok_or_else(|| SourceError::Other("invalid statuses index".to_owned()))?
            {
                url.query_pairs_mut().append_pair("statuses", value);
            }
        }

        self.fetch_mangas_page(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .strip_prefix("/en/comic/")
            .unwrap_or(&manga.url)
            .to_owned();
        let now_ms = (self.now)();
        if !self.site.chapters {
            let body = self
                .get_bytes(format!("{}/api/comics/{slug}", self.site.base_url))
                .await?;
            let details: MangaDto = serde_json::from_slice(&body)
                .map_err(|e| SourceError::Other(format!("json: {e}")))?;
            let chapter: ChapterDto = serde_json::from_slice(&body)
                .map_err(|e| SourceError::Other(format!("json: {e}")))?;
            return Ok(MangaUpdate {
                manga: details.to_smanga_details(&self.site.lang),
                chapters: vec![chapter.to_single_schapter(now_ms)],
                related: None,
            });
        }
        let updated_manga = if fetch_details {
            let dto: MangaDto = self
                .get_json(format!("{}/api/comics/{slug}", self.site.base_url))
                .await?;
            dto.to_smanga_details(&self.site.lang)
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            let list: Vec<ChapterDto> = self
                .get_json(format!("{}/api/comics/{slug}/chapters", self.site.base_url))
                .await?;
            list.iter()
                .map(|c| c.to_schapter_with_slug(&slug, now_ms))
                .collect()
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
        let manga_url = manga.map(|m| format!("{}{}", self.site.base_url, m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(format!("{}{}", self.site.base_url, c.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let dto: PageListResponseDto = self
            .get_json(format!(
                "{}/api/comics/{}/images",
                self.site.base_url, chapter.url
            ))
            .await?;
        Ok(dto.into_page_list())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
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
