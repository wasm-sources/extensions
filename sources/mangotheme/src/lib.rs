mod decrypt;
mod dto;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    MangoThemeAuthRequestDto, MangoThemeLoginResponseDto, MangoThemeMangaDto,
    MangoThemePageChapterDto, MangoThemeResponse, create_timed_web_url_hash,
    extract_chapter_manga_id, extract_chapter_number, extract_manga_id, extract_stored_slug,
    to_absolute_url,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

static API_TOKEN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"apiToken:.([^`]+)").ok());
static ENV_LINK_SEL: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("link[href*=env]").ok());

#[derive(Default)]
struct AuthState {
    email: String,
    password: String,
    token: String,
}

pub struct MangoTheme {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    auth: Mutex<AuthState>,
    api_token: Mutex<Option<String>>,
}

impl MangoTheme {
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
            auth: Mutex::new(AuthState::default()),
            api_token: Mutex::new(None),
        }
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn api_url(&self) -> String {
        self.config
            .api_url
            .clone()
            .unwrap_or_else(|| format!("{}/api", self.config.base_url))
    }

    fn cdn_url(&self) -> &str {
        self.config
            .cdn_url
            .as_deref()
            .unwrap_or(self.config.base_url.as_str())
    }

    fn accept_language(&self) -> String {
        format!("{}, en-US;q=0.8, en;q=0.7", self.config.lang)
    }

    async fn resolve_api_token(&self) -> String {
        if let Ok(guard) = self.api_token.lock()
            && let Some(token) = guard.as_ref()
        {
            return token.clone();
        }
        let fetched = self.fetch_britannia_api_token().await.unwrap_or_default();
        if let Ok(mut guard) = self.api_token.lock() {
            *guard = Some(fetched.clone());
        }
        fetched
    }

    async fn fetch_britannia_api_token(&self) -> Option<String> {
        let base_url = Url::parse(&self.config.base_url).ok()?;
        let response = self
            .net
            .send(Request::get(base_url.to_string()))
            .await
            .ok()?;
        let env_url = {
            let doc = Html::parse_document(&response.text());
            let selector = ENV_LINK_SEL.as_ref()?;
            let href = doc.select(selector).next()?.attr("href")?;
            let resolved_base = Url::parse(&response.url).unwrap_or(base_url);
            resolved_base.join(href).ok()?
        };
        let script_response = self
            .net
            .send(Request::get(env_url.to_string()))
            .await
            .ok()?;
        let script_body = script_response.text();
        API_TOKEN_RE
            .as_ref()?
            .captures(&script_body)?
            .get(1)
            .map(|m| m.as_str().to_owned())
    }

    async fn apply_headers(&self, mut request: Request) -> Request {
        request = request.header("Accept-Language", self.accept_language());
        if self.has_quirk(Quirk::BritanniaEnvApiToken) {
            let token = self.resolve_api_token().await;
            request = request
                .header("X-API-Token", token)
                .header("X-Brit-Cache", "true")
                .header("X-Noencryptionbritta", "1");
        }
        request
    }

    async fn get_token(&self) -> String {
        let (email, password, saved) = self.auth.lock().map_or_else(
            |_| (String::new(), String::new(), String::new()),
            |guard| {
                (
                    guard.email.clone(),
                    guard.password.clone(),
                    guard.token.clone(),
                )
            },
        );
        if email.is_empty() || password.is_empty() {
            return String::new();
        }
        if !saved.is_empty() {
            return saved;
        }
        self.login(&email, &password).await
    }

    async fn login(&self, email: &str, password: &str) -> String {
        let Ok(body) = serde_json::to_vec(&MangoThemeAuthRequestDto { email, password }) else {
            return String::new();
        };
        let url = format!("{}/auth/login", self.api_url());
        let request = self
            .apply_headers(Request::post(url, body).header("Content-Type", "application/json"))
            .await;
        let Ok(response) = self.net.send(request).await else {
            return String::new();
        };
        if !(200..300).contains(&response.code) {
            return String::new();
        }
        let Ok(parsed) = serde_json::from_str::<MangoThemeLoginResponseDto>(&response.text())
        else {
            return String::new();
        };
        let token = parsed
            .token
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_default();
        if !token.is_empty()
            && let Ok(mut guard) = self.auth.lock()
        {
            guard.token.clone_from(&token);
        }
        token
    }

    fn clear_token(&self) {
        if let Ok(mut guard) = self.auth.lock() {
            guard.token.clear();
        }
    }

    async fn send_api_get(&self, url: String) -> Result<String, SourceError> {
        let base_request = self.apply_headers(Request::get(url)).await;
        let response = if self.config.requires_login
            && requires_authorization(&base_request.url, &self.api_url())
        {
            self.send_authenticated(base_request).await?
        } else {
            self.net.send(base_request).await?
        };
        let response = response.success()?;
        let body = response.text();
        if is_encrypted(&response) {
            decrypt::decrypt(&body, &self.config.encryption_key)
        } else {
            Ok(body)
        }
    }

    async fn send_authenticated(&self, base_request: Request) -> Result<Response, SourceError> {
        let token = self.get_token().await;
        let first_request = if token.is_empty() {
            base_request.clone()
        } else {
            base_request
                .clone()
                .header("Authorization", format!("Bearer {token}"))
        };
        let response = self.net.send(first_request).await?;
        if response.code != 401 {
            return Ok(response);
        }

        self.clear_token();
        let refreshed = self.get_token().await;
        if !refreshed.is_empty() {
            let retried = self
                .net
                .send(base_request.header("Authorization", format!("Bearer {refreshed}")))
                .await?;
            if retried.code != 401 {
                return Ok(retried);
            }
        }
        Err(SourceError::Other(
            self.config.login_required_message.clone(),
        ))
    }

    async fn fetch_mangas_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let body = self.send_api_get(url).await?;
        let parsed: MangoThemeResponse<Vec<MangoThemeMangaDto>> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page = parsed
            .pagination
            .as_ref()
            .is_some_and(|pagination| pagination.has_next_page);
        let items = parsed.into_items()?;
        let cdn = self.cdn_url();
        let mangas = items
            .iter()
            .map(|dto| dto.to_smanga(cdn, None))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn build_search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/obras", self.api_url()))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("pagina", &page.to_string());
            pairs.append_pair("limite", &self.config.search_page_size.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("busca", query);
            }

            let mut status_idx: usize = 0;
            let mut format_idx: usize = 0;
            let mut min_chapters = String::new();
            let mut checked_tags = vec![false; self.config.tag_options.len()];

            for change in filters {
                match change.position {
                    0 => {
                        if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        {
                            status_idx = idx;
                        }
                    }
                    1 => {
                        if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        {
                            format_idx = idx;
                        }
                    }
                    2 => {
                        if let Some(text) = &change.text_state {
                            min_chapters.clone_from(text);
                        }
                    }
                    3 => {
                        if let Some(inner) = change.group_change.as_deref()
                            && let Some(flag) = inner.check_box_state
                            && let Ok(pos) = usize::try_from(inner.position)
                            && let Some(slot) = checked_tags.get_mut(pos)
                        {
                            *slot = flag;
                        }
                    }
                    _ => {}
                }
            }

            if let Some(opt) = self.config.status_options.get(status_idx)
                && !opt.value.is_empty()
            {
                pairs.append_pair("status_id", &opt.value);
            }
            if let Some(opt) = self.config.format_options.get(format_idx)
                && !opt.value.is_empty()
            {
                pairs.append_pair("formato_id", &opt.value);
            }
            let trimmed_min = min_chapters.trim();
            if trimmed_min.parse::<i32>().is_ok() {
                pairs.append_pair("min_capitulos", trimmed_min);
            }
            let tag_ids: Vec<&str> = self
                .config
                .tag_options
                .iter()
                .zip(checked_tags.iter())
                .filter_map(|(opt, &checked)| checked.then_some(opt.value.as_str()))
                .collect();
            if !tag_ids.is_empty() {
                pairs.append_pair("tag_ids", &tag_ids.join(","));
            }
        }
        Ok(url.to_string())
    }

    fn build_timed_web_manga_reference(&self, manga_id: &str, hash: &str) -> String {
        if self.has_quirk(Quirk::CompactTimedWebMangaReference) {
            let first = manga_id
                .chars()
                .next()
                .map_or_else(String::new, |ch| ch.to_string());
            format!("{manga_id}{hash}{first}")
        } else {
            format!("{manga_id}-{hash}")
        }
    }

    fn build_web_manga_slug(&self, manga_id: &str) -> String {
        if let Some(salt) = self.config.web_url_salt.as_deref() {
            let hash = create_timed_web_url_hash(
                manga_id,
                salt,
                (self.now)(),
                self.config.web_url_window_millis,
            );
            self.build_timed_web_manga_reference(manga_id, &hash)
        } else {
            manga_id.to_owned()
        }
    }

    fn to_web_manga_reference(&self, url: &str) -> String {
        let stored_slug = extract_stored_slug(url);
        if self.config.web_url_salt.is_some() {
            self.build_web_manga_slug(extract_manga_id(url))
        } else if !stored_slug.is_empty() {
            stored_slug.to_owned()
        } else {
            extract_manga_id(url).to_owned()
        }
    }

    fn extract_chapter_web_manga_reference(&self, url: &str) -> String {
        let stored_slug = extract_stored_slug(url);
        if self.config.web_url_salt.is_some() {
            self.build_web_manga_slug(extract_chapter_manga_id(url))
        } else if !stored_slug.is_empty() {
            stored_slug.to_owned()
        } else {
            extract_chapter_manga_id(url).to_owned()
        }
    }

    fn manga_web_url(&self, manga: &SManga) -> String {
        format!(
            "{}/{}/{}",
            self.config.base_url,
            self.config.web_manga_path_segment,
            self.to_web_manga_reference(&manga.url)
        )
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        format!(
            "{}/{}/{}/{}/{}",
            self.config.base_url,
            self.config.web_manga_path_segment,
            self.extract_chapter_web_manga_reference(&chapter.url),
            self.config.web_chapter_path_segment,
            extract_chapter_number(&chapter.url)
        )
    }

    fn build_preferences(&self) -> Vec<Preference> {
        if !self.config.requires_login {
            return Vec::new();
        }
        let (email, password) = self.auth.lock().map_or_else(
            |_| (String::new(), String::new()),
            |guard| (guard.email.clone(), guard.password.clone()),
        );
        let email_dialog = format!(
            "{}\n\n{}",
            self.config
                .login_dialog_message_format
                .replacen("%s", "seu e-mail", 1),
            self.config.login_warning_message
        );
        let password_dialog = format!(
            "{}\n\n{}",
            self.config
                .login_dialog_message_format
                .replacen("%s", "sua senha", 1),
            self.config.login_warning_message
        );
        vec![
            Preference::EditTextPreference {
                key: Some(self.config.email_preference_key.clone()),
                title: Some(self.config.email_preference_title.clone()),
                summary: Some(self.config.email_preference_summary.clone()),
                visible: true,
                enabled: true,
                current_value: Some(email),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: Some(email_dialog),
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(self.config.password_preference_key.clone()),
                title: Some(self.config.password_preference_title.clone()),
                summary: Some(self.config.password_preference_summary.clone()),
                visible: true,
                enabled: true,
                current_value: Some(password),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: Some(password_dialog),
                text: None,
            },
        ]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = self.apply_headers(Request::get(url)).await;
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

fn requires_authorization(request_url: &str, api_url: &str) -> bool {
    let Ok(req) = Url::parse(request_url) else {
        return false;
    };
    let Ok(api) = Url::parse(api_url) else {
        return false;
    };
    req.host_str() == api.host_str()
        && req.path().starts_with("/api/")
        && req.path() != "/api/auth/login"
}

fn is_encrypted(response: &Response) -> bool {
    response.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("x-encrypted") && value.eq_ignore_ascii_case("true")
    })
}

#[async_trait]
impl Source for MangoTheme {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .send_api_get(format!(
                "{}/obras/top10/views?periodo=total",
                self.api_url()
            ))
            .await?;
        let parsed: MangoThemeResponse<Vec<MangoThemeMangaDto>> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let items = parsed.into_items()?;
        let cdn = self.cdn_url();
        let mangas = items
            .iter()
            .map(|dto| dto.to_smanga(cdn, None))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/capitulos/recentes?pagina={page}&limite={}",
            self.api_url(),
            self.config.latest_page_size
        );
        self.fetch_mangas_page(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.build_search_url(page, query, filters)?;
        self.fetch_mangas_page(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: self
                    .config
                    .status_options
                    .iter()
                    .map(|opt| opt.name.clone())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Formato".to_owned(),
                values: self
                    .config
                    .format_options
                    .iter()
                    .map(|opt| opt.name.clone())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Capítulos mínimos".to_owned(),
                default: String::new(),
            },
        ];
        if !self.config.tag_options.is_empty() {
            filters.push(Filter::Group {
                name: "Tags".to_owned(),
                filters: self
                    .config
                    .tag_options
                    .iter()
                    .map(|opt| Filter::CheckBox {
                        name: opt.name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        }
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let stored = extract_stored_slug(&manga.url);
        let stored_slug = (!stored.is_empty()).then_some(stored);
        let manga_id = extract_manga_id(&manga.url);
        let body = self
            .send_api_get(format!("{}/obras/{manga_id}", self.api_url()))
            .await?;
        let parsed: MangoThemeResponse<MangoThemeMangaDto> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let dto = parsed.into_items()?;
        let fallback_slug = dto.slug.as_deref().or(stored_slug);
        let mut chapters: Vec<SChapter> = dto
            .chapters
            .iter()
            .map(|ch| ch.to_schapter(fallback_slug))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        let mut details = dto.to_smanga(self.cdn_url(), stored_slug)?;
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
        let manga_url = manga.map(|item| self.manga_web_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = extract_chapter_manga_id(&chapter.url);
        let chapter_number = extract_chapter_number(&chapter.url);
        let body = self
            .send_api_get(format!(
                "{}/obras/{manga_id}/capitulos/{chapter_number}",
                self.api_url()
            ))
            .await?;
        let parsed: MangoThemeResponse<MangoThemePageChapterDto> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut raw_pages = parsed.into_items()?.pages;
        raw_pages.sort_by_key(|page| page.number);
        let cdn = self.cdn_url();
        let pages: Vec<Page> = raw_pages
            .iter()
            .filter_map(|page| {
                page.url
                    .as_deref()
                    .and_then(|url| to_absolute_url(url, cdn))
            })
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect();
        if pages.is_empty() {
            return Err(SourceError::Other(
                "No valid page URLs found in chapter response".to_owned(),
            ));
        }
        Ok(pages)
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

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if !self.config.requires_login {
            return Ok(Vec::new());
        }
        if let Ok(mut guard) = self.auth.lock() {
            match (position, value) {
                (0, PrefValue::Text(email)) => {
                    guard.email = email;
                    guard.token.clear();
                }
                (1, PrefValue::Text(password)) => {
                    guard.password = password;
                    guard.token.clear();
                }
                _ => {}
            }
        }
        self.preferences().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_search_urls_with_filters() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = MangoTheme::new(
            sites::site("bladetoons").map_err(SourceError::Other)?,
            net,
            clock,
        );
        let url = source.build_search_url(
            2,
            "solo",
            &[
                FilterChange {
                    position: 0,
                    select_state: Some(1),
                    ..FilterChange::default()
                },
                FilterChange {
                    position: 1,
                    select_state: Some(5),
                    ..FilterChange::default()
                },
                FilterChange {
                    position: 2,
                    text_state: Some(" 10 ".to_owned()),
                    ..FilterChange::default()
                },
                FilterChange {
                    position: 3,
                    group_change: Some(Box::new(FilterChange {
                        position: 1,
                        check_box_state: Some(true),
                        ..FilterChange::default()
                    })),
                    ..FilterChange::default()
                },
            ],
        )?;
        assert_eq!(
            url,
            "https://api.bladetoons.com/api/obras?pagina=2&limite=20&busca=solo&status_id=6&formato_id=25&min_capitulos=10&tag_ids=2"
        );
        Ok(())
    }

    #[test]
    fn builds_timed_and_slug_web_urls() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 1_796_549_386_589);
        let blade = MangoTheme::new(
            sites::site("bladetoons").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        let manga = SManga {
            url: "/obra/1404?slug=imperador-demoniaco".to_owned(),
            ..SManga::default()
        };
        let hash = create_timed_web_url_hash(
            "1404",
            "mango-secret-salt-2024",
            1_796_549_386_589,
            7_200_000,
        );
        assert_eq!(
            blade.manga_web_url(&manga),
            format!("https://bladetoons.com/obra/1404{hash}1")
        );

        let imperio = MangoTheme::new(sites::site("imperiodabritannia").unwrap(), net, clock);
        assert_eq!(
            imperio.manga_web_url(&manga),
            "https://imperiodabritannia.net/manga/imperador-demoniaco"
        );
    }
}
