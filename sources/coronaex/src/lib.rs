#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod image;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use dto::{ChapterDetails, LoginResponse, TitleDetails, TitleResponse, ViewerResponse};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://to-corona-ex.com";
const API_URL: &str = "https://api.to-corona-ex.com";
const SOURCE_ID: i64 = 4_760_608_706_245_794_364;
const API_KEY: &str = "K4FWy7Iqott9mrw37hDKfZ2gcLOwO-kiLHTwXT8ad1E=";
const LOGIN_KEY: &str = "AIzaSyCeiy1JMHVkFuI8zbiAxMjNO3zoXECENhE";
const HIDE_LOCKED_PREF: &str = "hide_locked";
const EMAIL_PREF: &str = "email_pref";
const PASSWORD_PREF: &str = "password_pref";
const TOKEN_TTL_MS: i64 = 3_600_000;
const GENRES: &[(&str, &str); 23] = &[
    ("少女マンガ", "41114554925057"),
    ("青年マンガ", "41114574733314"),
    ("少年マンガ", "41114587152387"),
    ("4コママンガ", "41114611564548"),
    ("Celicaコミックス", "233327015772195"),
    ("女性マンガ", "234901641199652"),
    ("コロナ・コミックス", "235983585656869"),
    ("完結", "235983604236326"),
    ("特別短期連載", "235983620751399"),
    ("アニメ化", "235983640330280"),
    ("オリジナル作品", "235983659499561"),
    ("恋愛", "235983673786410"),
    ("ファンタジー", "235983689498667"),
    ("異世界・転生", "235983706292268"),
    ("VRゲーム", "235983724527661"),
    ("ほのぼの", "235983737339950"),
    ("ハーレム", "235983751118895"),
    ("グルメ", "235983762554928"),
    ("学園・青春", "235983773859889"),
    ("悪役令嬢", "235983791898674"),
    ("ホラー・ミステリー", "235983807610931"),
    ("歴史・時代", "235983822307380"),
    ("バトル・アクション", "236305616191542"),
];

static CURSOR: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));

pub struct Coronaex {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
    email: Mutex<String>,
    password: Mutex<String>,
    token: Mutex<Option<String>>,
    refresh_token: Mutex<String>,
    expires: Mutex<i64>,
    login_failed: Mutex<bool>,
}

impl Coronaex {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Corona EX".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Corona EX ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
            email: Mutex::new(String::new()),
            password: Mutex::new(String::new()),
            token: Mutex::new(None),
            refresh_token: Mutex::new(String::new()),
            expires: Mutex::new(0),
            login_failed: Mutex::new(false),
        }
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn email(&self) -> String {
        self.email
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.clone())
    }

    fn password(&self) -> String {
        self.password
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.clone())
    }

    fn stored_token(&self) -> Option<String> {
        self.token.lock().ok().and_then(|guard| guard.clone())
    }

    fn stored_refresh(&self) -> String {
        self.refresh_token
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.clone())
    }

    fn expiry(&self) -> i64 {
        self.expires.lock().map_or(0, |guard| *guard)
    }

    fn failed(&self) -> bool {
        self.login_failed.lock().is_ok_and(|guard| *guard)
    }

    fn set_failed(&self, failed: bool) {
        if let Ok(mut guard) = self.login_failed.lock() {
            *guard = failed;
        }
    }

    fn store_tokens(&self, tokens: &LoginResponse, expires: i64) {
        if let Ok(mut guard) = self.token.lock() {
            *guard = Some(tokens.id_token.clone());
        }
        if let Ok(mut guard) = self.refresh_token.lock() {
            guard.clone_from(&tokens.refresh_token);
        }
        if let Ok(mut guard) = self.expires.lock() {
            *guard = expires;
        }
    }

    fn clear_tokens(&self) {
        self.set_failed(false);
        if let Ok(mut guard) = self.token.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.refresh_token.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.expires.lock() {
            *guard = 0;
        }
    }

    fn cursor() -> Option<String> {
        CURSOR.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_cursor(cursor: Option<String>) {
        if let Ok(mut guard) = CURSOR.lock() {
            *guard = cursor;
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Api-Environment-Key", API_KEY))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn manga_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let result: TitleResponse = self.get_json(url).await?;
        Self::store_cursor(result.next_cursor.clone());
        Ok(MangasPage {
            mangas: result
                .resources
                .iter()
                .map(dto::TitleResources::to_smanga)
                .collect(),
            has_next_page: result.next_cursor.is_some(),
        })
    }

    async fn login(&self) -> Result<Option<LoginResponse>, SourceError> {
        let email = self.email();
        let password = self.password();
        if email.is_empty() || password.is_empty() {
            return Ok(None);
        }
        let body = format!(
            "{{\"email\":{},\"password\":{},\"returnSecureToken\":true}}",
            json_string(&email),
            json_string(&password)
        );
        let url = format!(
            "https://identitytoolkit.googleapis.com/v1/accounts:signInWithPassword?key={LOGIN_KEY}"
        );
        match self.post_json(url, body).await {
            Ok(response) => Ok(Some(response)),
            Err(SourceError::Http { .. }) => {
                self.set_failed(true);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    async fn refresh(&self, refresh_token: &str) -> Result<Option<LoginResponse>, SourceError> {
        let body = format!(
            "{{\"grant_type\":\"refresh_token\",\"refresh_token\":{}}}",
            json_string(refresh_token)
        );
        let url = format!("https://securetoken.googleapis.com/v1/token?key={LOGIN_KEY}");
        match self.post_json(url, body).await {
            Ok(response) => Ok(Some(response)),
            Err(SourceError::Http { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn post_json(&self, url: String, body: String) -> Result<LoginResponse, SourceError> {
        let response = self
            .net
            .send(
                Request::post(url, body.into_bytes())
                    .header("Content-Type", "application/json")
                    .header("X-Api-Environment-Key", API_KEY),
            )
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn token(&self) -> Result<Option<String>, SourceError> {
        if self.failed() {
            return Ok(None);
        }
        let now = (self.now)();
        if now < self.expiry()
            && let Some(token) = self.stored_token()
        {
            return Ok(Some(token));
        }
        let refresh_token = self.stored_refresh();
        let refreshed = if refresh_token.is_empty() {
            None
        } else {
            self.refresh(&refresh_token).await?
        };
        let tokens = match refreshed {
            Some(tokens) => Some(tokens),
            None => self.login().await?,
        };
        let Some(tokens) = tokens else {
            return Ok(None);
        };
        self.store_tokens(&tokens, now + TOKEN_TTL_MS);
        Ok(Some(tokens.id_token))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let email = self.email();
        let password = self.password();
        vec![
            Preference::SwitchPreference {
                key: Some(HIDE_LOCKED_PREF.to_owned()),
                title: Some("Hide Locked Chapters".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(self.hides_locked()),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(EMAIL_PREF.to_owned()),
                title: Some("E-Mail".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: (!email.is_empty()).then_some(email),
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PASSWORD_PREF.to_owned()),
                title: Some("Password".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: (!password.is_empty()).then_some(password),
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

fn build_url(base: &str, params: &[(&str, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(key);
        url.push('=');
        url.push_str(&query_encode(value));
    }
    url
}

fn after_than(cursor: Option<&str>) -> Vec<(&'static str, String)> {
    cursor.map_or_else(Vec::new, |cursor| vec![("after_than", cursor.to_owned())])
}

#[async_trait]
impl Source for Coronaex {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Genres".to_owned(),
            values: GENRES.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, PrefValue::Bool(hide)) => {
                if let Ok(mut guard) = self.hide_locked.lock() {
                    *guard = hide;
                }
            }
            (1, PrefValue::Text(email)) => {
                if let Ok(mut guard) = self.email.lock() {
                    *guard = email;
                }
                self.clear_tokens();
            }
            (2, PrefValue::Text(password)) => {
                if let Ok(mut guard) = self.password.lock() {
                    *guard = password;
                }
                self.clear_tokens();
            }
            _ => {}
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::store_cursor(None);
        } else if Self::cursor().is_none() {
            return Err(SourceError::Other(format!(
                "Can't load page {page} before page 1"
            )));
        }
        let mut params = vec![
            ("limit", "24".to_owned()),
            ("order", "asc".to_owned()),
            ("sort", "title_yomigana".to_owned()),
        ];
        params.extend(after_than(Self::cursor().as_deref()));
        self.manga_page(&build_url(&format!("{API_URL}/comics"), &params))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::store_cursor(None);
        }
        let mut params = vec![
            ("limit", "12".to_owned()),
            ("order", "desc".to_owned()),
            ("sort", "latest_episode_published_at".to_owned()),
        ];
        params.extend(after_than(Self::cursor().as_deref()));
        self.manga_page(&build_url(&format!("{API_URL}/comics"), &params))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::store_cursor(None);
        }
        if !query.is_empty() {
            let mut params = vec![("keyword", query.to_owned()), ("limit", "24".to_owned())];
            params.extend(after_than(Self::cursor().as_deref()));
            return self
                .manga_page(&build_url(&format!("{API_URL}/search/comics"), &params))
                .await;
        }
        let index = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or_default();
        let genre = GENRES.get(index).map_or(GENRES[0].1, |(_, id)| id);
        let mut params = vec![
            ("genre_id", genre.to_owned()),
            ("limit", "24".to_owned()),
            ("order", "asc".to_owned()),
            ("sort", "title_yomigana".to_owned()),
        ];
        params.extend(after_than(Self::cursor().as_deref()));
        self.manga_page(&build_url(&format!("{API_URL}/comics"), &params))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            let result: TitleDetails = self
                .get_json(&format!("{API_URL}/comics/{}", manga.url))
                .await?;
            result.to_smanga()
        } else {
            manga
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            self.fetch_chapters(&details.url).await?
        } else {
            chapters
        };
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}/comics/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/episodes/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let token = self.token().await?;
        let url = format!("{API_URL}/episodes/{}/begin_reading", chapter.url);
        let mut request = Request::get(url).header("X-Api-Environment-Key", API_KEY);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let response = self.net.send(request).await?;
        if response.code == 402 {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let result: ViewerResponse = serde_json::from_slice(&response.success()?.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))?;
        Ok(result
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.page_image_url),
                music_key: None,
            })
            .collect())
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
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let hash = image::drm_hash(&url);
        let fetched = self.fetch_file(&url).await?;
        let fetched = match hash {
            Some(hash) => Fetched {
                content_type: "image/jpeg".to_owned(),
                body: image::descramble(&fetched.body, &hash)?,
            },
            None => fetched,
        };
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }
}

impl Coronaex {
    async fn fetch_chapters(&self, comic_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let hide_locked = self.hides_locked();
        let mut chapters = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut params = vec![
                ("comic_id", comic_id.to_owned()),
                (
                    "episode_status",
                    "free_viewing,only_for_subscription".to_owned(),
                ),
                ("limit", "100".to_owned()),
                ("order", "desc".to_owned()),
                ("sort", "episode_order".to_owned()),
            ];
            params.extend(after_than(cursor.as_deref()));
            let result: ChapterDetails = self
                .get_json(&build_url(&format!("{API_URL}/episodes"), &params))
                .await?;
            for resource in &result.resources {
                if !hide_locked || !resource.is_locked() {
                    chapters.push(resource.to_schapter());
                }
            }
            cursor = result.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(chapters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_urls_follow_the_request_order() {
        assert_eq!(
            build_url(
                "https://api.to-corona-ex.com/comics",
                &[
                    ("limit", "24".to_owned()),
                    ("order", "asc".to_owned()),
                    ("sort", "title_yomigana".to_owned()),
                    ("after_than", "210945935507638".to_owned()),
                ]
            ),
            "https://api.to-corona-ex.com/comics?limit=24&order=asc&sort=title_yomigana&after_than=210945935507638"
        );
    }

    #[test]
    fn chapter_urls_encode_the_comic_id_and_status() {
        assert_eq!(
            build_url(
                "https://api.to-corona-ex.com/episodes",
                &[
                    ("comic_id", "/zzzz-missing".to_owned()),
                    (
                        "episode_status",
                        "free_viewing,only_for_subscription".to_owned()
                    ),
                ]
            ),
            "https://api.to-corona-ex.com/episodes?comic_id=%2Fzzzz-missing&episode_status=free_viewing%2Conly_for_subscription"
        );
    }

    #[test]
    fn the_genre_filter_lists_every_option() {
        assert_eq!(GENRES.len(), 23);
        assert_eq!(
            *GENRES.get(22).unwrap(),
            ("バトル・アクション", "236305616191542")
        );
    }
}
