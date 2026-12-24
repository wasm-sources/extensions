mod date;
mod dto;
mod image;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterResponse, DetailsResponse, Item, RankingResponse, SeriesResponse, ViewerResponse,
};
use crate::image::{decrypt, split_fragment};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://drecomi-plus.jp";
const API_URL: &str = "https://api.drecomi-plus.jp/api/v1/app";
const SOURCE_ID: i64 = 8_766_832_343_449_907_432;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const EMAIL_PREF_KEY: &str = "email_pref";
const PASSWORD_PREF_KEY: &str = "password_pref";

#[derive(Default)]
struct Settings {
    hide_locked: bool,
    email: Option<String>,
    password: Option<String>,
    token: Option<String>,
    refresh_token: String,
    expires: i64,
    login_failed: bool,
}

#[derive(Serialize)]
struct LoginRequest<'a> {
    email: &'a str,
    password: &'a str,
}

#[derive(Serialize)]
struct RefreshRequest<'a> {
    #[serde(rename = "refresh_token")]
    refresh_token: &'a str,
}

#[derive(Deserialize)]
struct LoginResponse {
    #[serde(rename = "access_token")]
    access_token: String,
    #[serde(rename = "refresh_token")]
    refresh_token: String,
    #[serde(rename = "expires_in")]
    expires_in: i64,
}

pub struct Drecomics {
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Mutex<Settings>,
}

impl Drecomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DreComi+".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("DreComi+ ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            settings: Mutex::new(Settings::default()),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let body = self.get_bytes(url).await?;
        serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_bytes(&self, url: &str) -> Result<Vec<u8>, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.body)
    }

    async fn series_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let result: SeriesResponse = self.get_json(url).await?;
        let mangas = result.items.iter().map(Item::to_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: result.pagination.has_next_page(),
        })
    }

    fn clear_tokens(&self) {
        if let Ok(mut settings) = self.settings.lock() {
            settings.login_failed = false;
            settings.token = None;
            settings.refresh_token = String::new();
            settings.expires = 0;
        }
    }

    async fn get_authed<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<T, SourceError> {
        let request = match self.api_token().await {
            Some(token) => Request::get(url).header("Authorization", format!("Bearer {token}")),
            None => Request::get(url),
        };
        let body = self.net.send(request).await?.success()?.body;
        serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn hide_locked(&self) -> bool {
        self.settings
            .lock()
            .is_ok_and(|settings| settings.hide_locked)
    }

    async fn api_token(&self) -> Option<String> {
        let (login_failed, expires, token, refresh_token) = {
            let settings = self.settings.lock().ok()?;
            (
                settings.login_failed,
                settings.expires,
                settings.token.clone(),
                settings.refresh_token.clone(),
            )
        };
        if login_failed {
            return None;
        }
        if (self.now)() < expires {
            return token;
        }
        let refreshed = if refresh_token.is_empty() {
            None
        } else {
            self.refresh(&refresh_token).await
        };
        let tokens = match refreshed {
            Some(tokens) => Some(tokens),
            None => self.login().await,
        }?;
        let expires_at = (self.now)() + tokens.expires_in * 1000;
        if let Ok(mut settings) = self.settings.lock() {
            settings.token = Some(tokens.access_token.clone());
            settings.refresh_token = tokens.refresh_token;
            settings.expires = expires_at;
        }
        Some(tokens.access_token)
    }

    async fn login(&self) -> Option<LoginResponse> {
        let (email, password) = {
            let settings = self.settings.lock().ok()?;
            (settings.email.clone()?, settings.password.clone()?)
        };
        if email.trim().is_empty() || password.trim().is_empty() {
            return None;
        }
        let body = serde_json::to_vec(&LoginRequest {
            email: &email,
            password: &password,
        })
        .ok()?;
        let request = Request::post(format!("{API_URL}/auth/login"), body)
            .header("Content-Type", "application/json");
        self.attempt(request).await
    }

    async fn refresh(&self, refresh_token: &str) -> Option<LoginResponse> {
        let body = serde_json::to_vec(&RefreshRequest { refresh_token }).ok()?;
        let request = Request::post(format!("{API_URL}/auth/refresh"), body)
            .header("Content-Type", "application/json");
        self.attempt(request).await
    }

    async fn attempt(&self, request: Request) -> Option<LoginResponse> {
        let response = self.net.send(request).await.ok()?;
        if let Ok(response) = response.success() {
            serde_json::from_slice(&response.body).ok()
        } else {
            if let Ok(mut settings) = self.settings.lock() {
                settings.login_failed = true;
            }
            None
        }
    }

    async fn fetch_chapters(&self, series_code: &str) -> Result<Vec<SChapter>, SourceError> {
        let hide_locked = self.hide_locked();
        let mut episodes: Vec<SChapter> = Vec::new();
        let mut page = 1;
        loop {
            let url = format!(
                "{API_URL}/episodes?series_code={}&page={page}&limit=200&sort=episode_number&order=desc",
                encode(series_code)
            );
            let result: ChapterResponse = self.get_authed(&url).await?;
            episodes.extend(
                result
                    .items
                    .iter()
                    .filter(|item| !hide_locked || !item.is_locked())
                    .map(|item| item.to_schapter(series_code, "episodes")),
            );
            if !result.pagination.has_next_page() {
                break;
            }
            page += 1;
        }
        let volumes_url = format!(
            "{API_URL}/volumes?series_code={}&page=1&limit=200&sort=volume_number&order=desc",
            encode(series_code)
        );
        let volumes: ChapterResponse = self.get_authed(&volumes_url).await?;
        episodes.extend(
            volumes
                .items
                .iter()
                .filter(|item| !hide_locked || (!item.is_locked() && !item.is_preview()))
                .map(|item| item.to_schapter(series_code, "volumes")),
        );
        Ok(episodes)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (hide_locked, email, password) = {
            let settings = self.settings.lock().ok();
            settings.map_or((false, None, None), |settings| {
                (
                    settings.hide_locked,
                    settings.email.clone(),
                    settings.password.clone(),
                )
            })
        };
        vec![
            Preference::SwitchPreference {
                key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
                title: Some("Hide Locked Chapters".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(hide_locked),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(EMAIL_PREF_KEY.to_owned()),
                title: Some("E-Mail".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: email,
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PASSWORD_PREF_KEY.to_owned()),
                title: Some("Password".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: password,
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(char::from(byte)),
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn memo_string<'a>(memo: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    memo.get(key).and_then(Value::as_str)
}

fn memo_bool(memo: &Map<String, Value>, key: &str) -> bool {
    memo.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
    let missing = || SourceError::Other("chapter memo is missing".to_owned());
    let series_code = memo_string(&chapter.memo, "seriesCode").ok_or_else(missing)?;
    let kind = memo_string(&chapter.memo, "type").ok_or_else(missing)?;
    let url = format!("{BASE_URL}/series/{series_code}/{kind}/{}", chapter.url);
    Ok(if memo_bool(&chapter.memo, "isPreview") {
        format!("{url}/trial")
    } else {
        url
    })
}

#[async_trait]
impl Source for Drecomics {
    fn info(&self) -> &SourceInfo {
        &self.info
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
        match (position, value) {
            (0, PrefValue::Bool(value)) => {
                if let Ok(mut settings) = self.settings.lock() {
                    settings.hide_locked = value;
                }
            }
            (1, PrefValue::Text(value)) => {
                self.clear_tokens();
                if let Ok(mut settings) = self.settings.lock() {
                    settings.email = Some(value);
                }
            }
            (2, PrefValue::Text(value)) => {
                self.clear_tokens();
                if let Ok(mut settings) = self.settings.lock() {
                    settings.password = Some(value);
                }
            }
            _ => {}
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/series/ranking?page={page}&limit=10");
        let result: RankingResponse = self.get_json(&url).await?;
        let mangas = result
            .items
            .iter()
            .map(|item| item.series.to_smanga())
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: result.pagination.has_next_page(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url =
            format!("{API_URL}/series?sort=latest_published_at&order=desc&page={page}&limit=18");
        self.series_page(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{API_URL}/series?keyword={}&page={page}&limit=18",
            encode(query)
        );
        self.series_page(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let url = format!("{API_URL}/series/{}", manga.url);
            let response: DetailsResponse = self.get_json(&url).await?;
            response.to_smanga()
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga.url).await?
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_url(chapter).ok())
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let missing = || SourceError::Other("chapter memo is missing".to_owned());
        let kind = memo_string(&chapter.memo, "type").ok_or_else(missing)?;
        let session = if memo_bool(&chapter.memo, "isPreview") {
            "trial-session"
        } else {
            "session"
        };
        let url = format!("{API_URL}/viewer/{kind}/{}/{session}", chapter.url);
        let request = match self.api_token().await {
            Some(token) => {
                Request::post(url, Vec::new()).header("Authorization", format!("Bearer {token}"))
            }
            None => Request::post(url, Vec::new()),
        };
        let response = self.net.send(request).await?;
        if is_viewer_denied(&response) {
            return Err(SourceError::Other(
                "Enter your credentials in Settings and purchase this product to read.".to_owned(),
            ));
        }
        let body = response.success()?.body;
        let viewer: ViewerResponse =
            serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(viewer
            .pages
            .into_iter()
            .map(|page| Page {
                index: page.page_number,
                url: String::new(),
                image_url: Some(format!(
                    "{}#{}:{}",
                    page.image_url, viewer.session_key, page.iv
                )),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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
        let (clean_url, fragment) = split_fragment(&url);
        let response = self.net.send(Request::get(clean_url)).await?.success()?;
        let fetched = match fragment {
            Some((key, iv)) => Response {
                body: decrypt(&response.body, key, iv)?,
                ..response
            }
            .into_fetched(),
            None => response.into_fetched(),
        };
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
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

fn is_viewer_denied(response: &Response) -> bool {
    (response.code == 401 || response.code == 403)
        && Url::parse(&response.url).is_ok_and(|url| {
            url.path_segments()
                .is_some_and(|mut segments| segments.nth(3) == Some("viewer"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::ChapterItem;

    #[test]
    fn encodes_the_series_code_like_the_original() {
        assert_eq!(encode("CD00007"), "CD00007");
        assert_eq!(encode("/zzzz-missing"), "%2Fzzzz-missing");
        assert_eq!(encode("a b"), "a%20b");
    }

    #[test]
    fn builds_episode_and_trial_urls_from_the_memo() {
        let mut memo = Map::new();
        memo.insert("seriesCode".to_owned(), Value::String("CD00007".to_owned()));
        memo.insert("type".to_owned(), Value::String("episodes".to_owned()));
        memo.insert("isPreview".to_owned(), Value::Bool(false));
        let chapter = SChapter {
            url: "CD00007-010-086".to_owned(),
            memo: memo.clone(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter).unwrap(),
            "https://drecomi-plus.jp/series/CD00007/episodes/CD00007-010-086"
        );
        memo.insert("isPreview".to_owned(), Value::Bool(true));
        let preview = SChapter {
            memo,
            ..chapter.clone()
        };
        assert_eq!(
            chapter_url(&preview).unwrap(),
            "https://drecomi-plus.jp/series/CD00007/episodes/CD00007-010-086/trial"
        );
    }

    #[test]
    fn flags_locked_and_preview_chapters() {
        let item: ChapterItem = serde_json::from_str(
            r#"{"actual_price":80,"code":"CD00007-010-085","episode_number":85,"is_purchased":false,"name":"第50話","publish_at":"2026-11-20T00:00:00+09:00"}"#,
        )
        .unwrap();
        assert!(item.is_locked());
        assert!(!item.is_preview());
        assert_eq!(item.to_schapter("CD00007", "episodes").name, "🔒 第50話");
        let purchased: ChapterItem = serde_json::from_str(
            r#"{"actual_price":80,"code":"v1","volume_number":9,"has_trial_read_pages":true,"is_purchased":false,"name":"Vol 9"}"#,
        )
        .unwrap();
        assert!(purchased.is_preview());
        let chapter = purchased.to_schapter("CD00007", "volumes");
        assert_eq!(chapter.chapter_number, 9.0);
        assert_eq!(chapter.name, "🔒 (Preview) Vol 9");
    }
}
