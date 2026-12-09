#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://roxinha.online";
const SOURCE_ID: i64 = 3_961_079_268_907_869_519;
const PAGE_SIZE: i32 = 24;
const EMAIL_PREF: &str = "email";
const PASSWORD_PREF: &str = "password";
const LOGIN_HINT: &str = "Informe o e-mail e a senha da sua conta da Roxinha para ler os capítulos";

const SORT_OPTIONS: &[&str] = &["title", "updated", "views", "rating"];
const SORT_NAMES: &[&str] = &["Título", "Atualização", "Visualizações", "Avaliação"];
const STATUS_VALUES: &[&str] = &["", "ongoing", "completed"];
const STATUS_NAMES: &[&str] = &["Todos", "Em andamento", "Concluído"];
const TYPE_VALUES: &[&str] = &["", "manga", "manhua", "manhwa", "webtoon"];
const TYPE_NAMES: &[&str] = &["Todos", "Manga", "Manhua", "Manhwa", "Webtoon"];

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

#[derive(Deserialize)]
struct LoginResponse {
    token: String,
}

#[derive(Deserialize)]
struct ErrorResponse {
    error: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    mangas: Vec<Manga>,
    #[serde(default, rename = "hasMore")]
    has_more: bool,
}

#[derive(Deserialize)]
struct Manga {
    id: i64,
    title: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    genres: Option<String>,
    #[serde(default)]
    chapters: Option<Vec<Chapter>>,
}

#[derive(Deserialize)]
struct Chapter {
    id: i64,
    #[serde(default, rename = "chapterNumber")]
    number: Option<f32>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Ticket {
    ticket: String,
}

#[derive(Deserialize)]
struct ChapterDetails {
    #[serde(default)]
    pages: Vec<String>,
}

impl Manga {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover
                .as_ref()
                .map(|cover| format!("{BASE_URL}{cover}")),
            author: self.author.clone(),
            description: self.description.clone(),
            genre: self.genres.clone(),
            status: match self.status.as_deref() {
                Some("ongoing") => STATUS_ONGOING,
                Some("completed") => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            },
            ..SManga::default()
        }
    }

    fn to_chapters(&self) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = self
            .chapters
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|chapter| SChapter {
                url: chapter.id.to_string(),
                name: chapter_name(chapter),
                chapter_number: chapter.number.unwrap_or(-1.0),
                date_upload: chapter.created_at.as_deref().map_or(0, parse_instant),
                ..SChapter::default()
            })
            .collect();
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        chapters
    }
}

fn chapter_name(chapter: &Chapter) -> String {
    if let Some(title) = chapter
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .filter(|title| title.parse::<f64>().is_err())
    {
        return title.to_owned();
    }
    match chapter.number {
        Some(number) => format!("Capítulo {number}"),
        None => "Capítulo".to_owned(),
    }
}

fn parse_instant(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn build_search_url(
    page: i32,
    query: &str,
    sort: SortSelection,
    status: &str,
    manga_type: &str,
    with_filters: bool,
) -> String {
    let index = usize::try_from(sort.index)
        .unwrap_or(0)
        .min(SORT_OPTIONS.len() - 1);
    let offset = i64::from(page - 1) * i64::from(PAGE_SIZE);
    let mut url = format!(
        "{BASE_URL}/api/manga/search/advanced?limit={PAGE_SIZE}&offset={offset}&mode=default"
    );
    if !query.trim().is_empty() {
        let _ = write!(url, "&q={}", query_encode(query));
    }
    let order = if sort.ascending { "ASC" } else { "DESC" };
    let _ = write!(
        url,
        "&sort={}&order={order}",
        query_encode(SORT_OPTIONS[index])
    );
    if with_filters {
        let _ = write!(
            url,
            "&status={}&type={}",
            query_encode(status),
            query_encode(manga_type)
        );
    }
    url
}

fn default_sort() -> SortSelection {
    SortSelection {
        index: 2,
        ascending: false,
    }
}

fn path_starts_api(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| {
        parsed
            .path_segments()
            .is_some_and(|mut segments| segments.next() == Some("api"))
    })
}

struct Credentials {
    email: String,
    password: String,
}

pub struct Roxinha {
    info: SourceInfo,
    net: Net,
    credentials: Mutex<Credentials>,
    token: Mutex<Option<String>>,
}

impl Roxinha {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Roxinha".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Roxinha ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            credentials: Mutex::new(Credentials {
                email: String::new(),
                password: String::new(),
            }),
            token: Mutex::new(None),
        }
    }

    fn api_url(path: &str) -> String {
        format!("{BASE_URL}/api{path}")
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (email, password) = self.credentials.lock().map_or_else(
            |_| (String::new(), String::new()),
            |guard| (guard.email.clone(), guard.password.clone()),
        );
        vec![
            Preference::EditTextPreference {
                key: Some(EMAIL_PREF.to_owned()),
                title: Some("E-mail".to_owned()),
                summary: Some(LOGIN_HINT.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(email),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PASSWORD_PREF.to_owned()),
                title: Some("Senha".to_owned()),
                summary: Some(LOGIN_HINT.to_owned()),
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

    fn cached_token(&self) -> Option<String> {
        self.token.lock().ok().and_then(|guard| guard.clone())
    }

    async fn token(&self) -> Result<Option<String>, SourceError> {
        if let Some(token) = self.cached_token() {
            return Ok(Some(token));
        }
        let (email, password) = self.credentials.lock().map_or_else(
            |_| (String::new(), String::new()),
            |guard| (guard.email.clone(), guard.password.clone()),
        );
        if email.is_empty() || password.is_empty() {
            return Ok(None);
        }
        let body = serde_json::json!({
            "email": email.trim(),
            "password": password,
            "rememberMe": true,
        });
        let bytes = serde_json::to_vec(&body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let request = Request::post(Self::api_url("/auth/login"), bytes)
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?;
        if response.code < 200 || response.code >= 300 {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let login: LoginResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        if let Ok(mut guard) = self.token.lock() {
            *guard = Some(login.token.clone());
        }
        Ok(Some(login.token))
    }

    fn clear_token(&self) {
        if let Ok(mut guard) = self.token.lock() {
            *guard = None;
        }
    }

    async fn send(&self, url: &str, headers: &[(&str, String)]) -> Result<Response, SourceError> {
        let is_api = path_starts_api(url);
        let token = if is_api { self.token().await? } else { None };
        let request = |token: Option<&str>| {
            let mut request = Request::get(url);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            match token {
                Some(token) => request.header("Authorization", format!("Bearer {token}")),
                None => request,
            }
        };
        let response = self.net.send(request(token.as_deref())).await?;
        if is_api && token.is_some() && response.code == 401 {
            self.clear_token();
            if let Some(fresh) = self.token().await? {
                return self.net.send(request(Some(fresh.as_str()))).await;
            }
            return self.net.send(request(None)).await;
        }
        Ok(response)
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.send(url, &[]).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn manga_update_inner(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}/manga/{}", Self::api_url(""), manga.url);
        let dto: Manga = self.get_json(&url).await?;
        let mut details = dto.to_smanga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: dto.to_chapters(),
        })
    }

    async fn manga_by_url(&self, url: &url::Url) -> Result<Option<SManga>, SourceError> {
        let Some(id) = url.path_segments().and_then(|mut segments| segments.nth(1)) else {
            return Ok(None);
        };
        let update = self
            .manga_update_inner(&SManga {
                url: id.to_owned(),
                ..SManga::default()
            })
            .await?;
        Ok(Some(update.manga))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(url, &[]).await?.success()?.into_fetched())
    }
}

fn error_message(body: &[u8], code: u16) -> String {
    serde_json::from_slice::<ErrorResponse>(body)
        .map_or_else(|_| format!("Erro HTTP {code}"), |error| error.error)
}

#[async_trait]
impl Source for Roxinha {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Ordenar por".to_owned(),
                values: SORT_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: Some(default_sort()),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tipo".to_owned(),
                values: TYPE_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.credentials.lock()
        {
            match position {
                0 => guard.email = text,
                1 => guard.password = text,
                _ => {}
            }
        }
        self.clear_token();
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = build_search_url(
            page,
            "",
            SortSelection {
                index: 2,
                ascending: false,
            },
            "",
            "",
            false,
        );
        self.search_page(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = build_search_url(
            page,
            "",
            SortSelection {
                index: 1,
                ascending: false,
            },
            "",
            "",
            false,
        );
        self.search_page(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = url::Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas: Vec<SManga> = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut sort = default_sort();
        let mut status = 0;
        let mut manga_type = 0;
        for change in filters {
            match change.position {
                0 => {
                    if let Some(state) = change.sort_state {
                        sort = state;
                    }
                }
                1 => status = change.select_state.unwrap_or_default(),
                2 => manga_type = change.select_state.unwrap_or_default(),
                _ => {}
            }
        }
        let status = usize::try_from(status)
            .ok()
            .and_then(|index| STATUS_VALUES.get(index))
            .copied()
            .unwrap_or_default();
        let manga_type = usize::try_from(manga_type)
            .ok()
            .and_then(|index| TYPE_VALUES.get(index))
            .copied()
            .unwrap_or_default();
        let url = build_search_url(page, query, sort, status, manga_type, true);
        self.search_page(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.manga_update_inner(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/manga/chapter/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{}/manga/chapter/{}", Self::api_url(""), chapter.url);
        let access = self.send(&format!("{chapter_url}/access"), &[]).await?;
        if access.code < 200 || access.code >= 300 {
            let message = error_message(&access.body, access.code);
            let message = if access.code == 401 {
                format!("{message}. {LOGIN_HINT}")
            } else {
                message
            };
            return Err(SourceError::Other(message));
        }
        let ticket: Ticket = serde_json::from_slice(&access.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let response = self
            .send(&chapter_url, &[("x-chapter-access", ticket.ticket)])
            .await?
            .success()?;
        let details: ChapterDetails = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(details
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{page}")),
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

impl Roxinha {
    async fn search_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let dto: SearchResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: dto.mangas.iter().map(Manga::to_smanga).collect(),
            has_next_page: dto.has_more,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_search_urls_in_request_order() {
        assert_eq!(
            build_search_url(2, "love", default_sort(), "", "", true),
            "https://roxinha.online/api/manga/search/advanced?limit=24&offset=24&mode=default&q=love&sort=views&order=DESC&status=&type="
        );
        assert_eq!(
            build_search_url(
                1,
                "",
                SortSelection {
                    index: 0,
                    ascending: true
                },
                "ongoing",
                "manga",
                true
            ),
            "https://roxinha.online/api/manga/search/advanced?limit=24&offset=0&mode=default&sort=title&order=ASC&status=ongoing&type=manga"
        );
    }

    #[test]
    fn names_chapters_like_the_original() {
        let chapter = |title: Option<&str>, number: Option<f32>| Chapter {
            id: 1,
            number,
            title: title.map(str::to_owned),
            created_at: None,
        };
        assert_eq!(
            chapter_name(&chapter(Some(""), Some(10.1))),
            "Capítulo 10.1"
        );
        assert_eq!(
            chapter_name(&chapter(Some("64"), Some(64.0))),
            "Capítulo 64"
        );
        assert_eq!(chapter_name(&chapter(Some("Extra"), Some(5.0))), "Extra");
        assert_eq!(chapter_name(&chapter(None, None)), "Capítulo");
    }

    #[test]
    fn detects_api_paths() {
        assert!(path_starts_api(
            "https://roxinha.online/api/manga/search/advanced"
        ));
        assert!(!path_starts_api("https://roxinha.online/manga/65"));
    }
}
