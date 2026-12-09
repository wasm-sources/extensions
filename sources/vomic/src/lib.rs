mod date;
mod dto;
mod sign;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{Envelope, LoginPayload, Manga, Pages, Token};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://vomicmh.com";
const API_URL: &str = "https://api.vomicmh.com/pics_new/pics";
const SOURCE_ID: i64 = 5_428_862_423_208_834_108;
const MANGA_LIMIT: i32 = 20;
const SEARCH_LIMIT: i32 = 10;
const UPDATE_LIMIT: i32 = 15;
const PREF_EMAIL: &str = "email";
const PREF_PASSWORD: &str = "password";

const SORTS: [(&str, &str); 3] = [("默认", ""), ("最热", "hot_value"), ("最新", "process_at")];
const STATUSES: [(&str, &str); 3] = [("全部", ""), ("连载中", "连载中"), ("已完结", "已完结")];
const CREATIVITIES: [(&str, &str); 4] = [
    ("全部", ""),
    ("原创", "原创"),
    ("汉化", "汉化"),
    ("转载", "转载"),
];
const REGIONS: [(&str, &str); 7] = [
    ("全部", ""),
    ("大陆", "大陆"),
    ("日本", "日本"),
    ("韩国", "韩国"),
    ("港台", "港台"),
    ("欧美", "欧美"),
    ("其他", "其他"),
];
const DISPLAY_TYPES: [(&str, &str); 4] = [
    ("全部", ""),
    ("条漫", "条漫"),
    ("页漫", "页漫"),
    ("其他", "其他"),
];

#[derive(Default)]
struct Settings {
    email: String,
    password: String,
    token: String,
}

pub struct Vomic {
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Mutex<Settings>,
}

impl Vomic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "vomic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("vomic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            settings: Mutex::new(Settings::default()),
        }
    }

    fn token(&self) -> String {
        self.settings
            .lock()
            .map_or_else(|_| String::new(), |settings| settings.token.clone())
    }

    fn api_request(&self, url: String) -> Request {
        let timestamp = ((self.now)() / 1000).to_string();
        let query = url.split_once('?').map_or("", |(_, query)| query);
        let signature = sign::sign(query, &timestamp).unwrap_or_default();
        Request::get(url)
            .header("user-agent", "Dart/3.13 (dart:io)")
            .header("platform", "android")
            .header("hide-content", "0")
            .header("name", "pics")
            .header("version", "1.2.1")
            .header("t", timestamp)
            .header("s", signature)
    }

    async fn fetch<T: serde::de::DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let request = self.api_request(url);
        let response = self.net.send(request).await?.success()?;
        let envelope: Envelope<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        envelope.result()
    }

    async fn login(&self) -> Result<(), SourceError> {
        let (email, password) = self.settings.lock().map_or_else(
            |_| (String::new(), String::new()),
            |settings| (settings.email.clone(), settings.password.clone()),
        );
        if email.is_empty() || password.is_empty() {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let body = serde_json::to_vec(&LoginPayload {
            identity: &email,
            password: &password,
        })
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(format!("{API_URL}/login"), body)
            .header("Content-Type", "application/json")
            .header("user-agent", "Dart/3.13 (dart:io)")
            .header("platform", "android")
            .header("hide-content", "0")
            .header("name", "pics")
            .header("version", "1.2.1");
        let response = self.net.send(request).await?.success()?;
        let envelope: Envelope<Token> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("login: {error}")))?;
        let token = envelope.result()?;
        if let Ok(mut settings) = self.settings.lock() {
            settings.token = token.token;
        }
        Ok(())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (email, password) = self.settings.lock().map_or_else(
            |_| (String::new(), String::new()),
            |settings| (settings.email.clone(), settings.password.clone()),
        );
        vec![
            Preference::EditTextPreference {
                key: Some(PREF_EMAIL.to_owned()),
                title: Some("📧 邮箱".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(email),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_PASSWORD.to_owned()),
                title: Some("🔑 密码".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(password),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }
}

fn select_value(
    changes: &[FilterChange],
    position: i32,
    options: &[(&'static str, &'static str)],
) -> &'static str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or("", |(_, value)| *value)
}

fn filter_list() -> Vec<Filter> {
    let mut filters = Vec::new();
    for (name, options) in [
        ("排序", &SORTS[..]),
        ("状态", &STATUSES[..]),
        ("来源", &CREATIVITIES[..]),
        ("地区", &REGIONS[..]),
        ("类型", &DISPLAY_TYPES[..]),
    ] {
        filters.push(Filter::Select {
            name: name.to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        });
    }
    filters.push(Filter::Separator {
        name: String::new(),
    });
    filters.push(Filter::Header {
        name: "Tap 'Reset' to load filters".to_owned(),
    });
    filters
}

#[async_trait]
impl Source for Vomic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0 | 1, PrefValue::Text(text)) = (position, value)
            && let Ok(mut settings) = self.settings.lock()
        {
            if position == 0 {
                settings.email = text;
            } else {
                settings.password = text;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url =
            format!("{API_URL}/c/getCartoonList?page={page}&limit={MANGA_LIMIT}&sort=hot_value");
        let mangas: Vec<Manga> = self.fetch(url).await?;
        let count = mangas.len();
        Ok(MangasPage {
            mangas: mangas.iter().map(Manga::to_smanga).collect(),
            has_next_page: count >= usize::try_from(MANGA_LIMIT).unwrap_or(usize::MAX),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/c/getUpdateBook?page={page}&limit={UPDATE_LIMIT}");
        let mangas: Vec<Manga> = self.fetch(url).await?;
        let count = mangas.len();
        Ok(MangasPage {
            mangas: mangas.iter().map(Manga::to_smanga).collect(),
            has_next_page: count >= usize::try_from(UPDATE_LIMIT).unwrap_or(usize::MAX),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.is_empty() {
            format!(
                "{API_URL}/c/getCartoonList?page={page}&limit={MANGA_LIMIT}&sort={}&process={}&creativity={}&region={}&dis_type={}&cat_id=0",
                select_value(changes, 0, &SORTS),
                select_value(changes, 1, &STATUSES),
                select_value(changes, 2, &CREATIVITIES),
                select_value(changes, 3, &REGIONS),
                select_value(changes, 4, &DISPLAY_TYPES),
            )
        } else {
            format!(
                "{API_URL}/c/getCartoonList?page={page}&limit={SEARCH_LIMIT}&keyword={}",
                encode(query)
            )
        };
        let limit = if query.is_empty() {
            MANGA_LIMIT
        } else {
            SEARCH_LIMIT
        };
        let mangas: Vec<Manga> = self.fetch(url).await?;
        let count = mangas.len();
        Ok(MangasPage {
            mangas: mangas.iter().map(Manga::to_smanga).collect(),
            has_next_page: count >= usize::try_from(limit).unwrap_or(usize::MAX),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url;
        let details: Manga = self
            .fetch(format!("{API_URL}/c/getCartoonInfoV1?car_id={id}"))
            .await?;
        Ok(MangaUpdate {
            manga: details.to_smanga(),
            chapters: details.chapters(),
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/detail/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let mut parts = chapter.url.split('/');
                let manga_id = parts.next().unwrap_or_default();
                let chapter_id = parts.next().unwrap_or_default();
                Some(format!("{BASE_URL}/chapter/{manga_id}/{chapter_id}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter
            .url
            .split_once('/')
            .map_or(chapter.url.as_str(), |(_, id)| id);
        let url = format!("{API_URL}/c/getChapterInfo?c_id={chapter_id}");
        let token = self.token();
        let request = self
            .api_request(url.clone())
            .header("Authorization", format!("Bearer {token}"));
        let response = self.net.send(request).await?;
        let response = if (200..300).contains(&response.code) {
            response
        } else {
            self.login().await?;
            let token = self.token();
            let retry = self
                .api_request(url)
                .header("Authorization", format!("Bearer {token}"));
            self.net.send(retry).await?.success()?
        };
        let envelope: Envelope<Pages> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("pages: {error}")))?;
        let pages = envelope.result()?;
        Ok(pages
            .images
            .iter()
            .enumerate()
            .filter_map(|(index, image)| {
                image.url.as_ref().map(|url| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url.clone()),
                })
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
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
            b' ' => {
                let _ = write!(out, "%20");
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_search_url_with_every_filter() {
        let changes = [
            FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(3),
                ..FilterChange::default()
            },
        ];
        assert_eq!(select_value(&changes, 0, &SORTS), "hot_value");
        assert_eq!(select_value(&changes, 2, &CREATIVITIES), "转载");
        assert_eq!(select_value(&changes, 3, &REGIONS), "");
    }

    #[test]
    fn encodes_the_keyword() {
        assert_eq!(encode("love"), "love");
        assert_eq!(encode("a b"), "a%20b");
    }
}
