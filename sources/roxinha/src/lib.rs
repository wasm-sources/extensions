mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://roxinha.online";
const SOURCE_ID: i64 = 3_961_079_268_907_869_519;
const PAGE_SIZE: i32 = 24;
const EMAIL_PREF: &str = "email";
const PASSWORD_PREF: &str = "password";
const LOGIN_HINT: &str = "Informe o e-mail e a senha da sua conta da Roxinha para ler os capítulos";
const LOGIN_MESSAGE: &str = "Faça login na WebView para ler os capítulos";

const SESSION_ERRORS: &[&str] = &[
    "token nao fornecido",
    "token invalido ou expirado",
    "usuario inativo ou nao encontrado",
];

const SORT_OPTIONS: &[&str; 4] = &["title", "updated", "views", "rating"];
const SORT_NAMES: &[&str] = &["Título", "Atualização", "Visualizações", "Avaliação"];
const STATUS_VALUES: &[&str] = &["", "ongoing", "completed"];
const STATUS_NAMES: &[&str] = &["Todos", "Em andamento", "Concluído"];
const TYPE_VALUES: &[&str] = &["", "manga", "manhua", "manhwa", "webtoon"];
const TYPE_NAMES: &[&str] = &["Todos", "Manga", "Manhua", "Manhwa", "Webtoon"];

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
struct LoginResponse {
    token: String,
}

#[derive(Deserialize)]
struct ErrorResponse {
    #[serde(default)]
    error: Option<String>,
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
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default, rename = "title_original")]
    title_original: Option<String>,
    #[serde(default, rename = "alt_titles")]
    alt_titles: Option<String>,
    #[serde(default)]
    chapters: Option<Vec<Chapter>>,
}

#[derive(Deserialize)]
struct Chapter {
    id: i64,
    #[serde(default, rename = "chapterNumber")]
    number: Option<f64>,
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

fn resolve_base_url(path: &str) -> Option<String> {
    Url::parse(BASE_URL)
        .ok()
        .and_then(|base| base.join(path).ok())
        .map(Into::into)
}

fn parse_status(status: Option<&str>) -> i32 {
    let normalized = status.map(|value| value.trim().to_lowercase());
    match normalized.as_deref() {
        Some(
            "ongoing"
            | "publishing"
            | "currently_publishing"
            | "em_andamento"
            | "em andamento"
            | "lancamento"
            | "lançamento",
        ) => STATUS_ONGOING,
        Some("completed" | "complete" | "finished" | "finished_publishing" | "completo") => {
            STATUS_COMPLETED
        }
        Some("dropped" | "dropado") => 7,
        Some("cancelled" | "canceled" | "discontinued" | "cancelado") => STATUS_CANCELLED,
        Some("hiatus" | "on_hiatus" | "hiato") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn strip_diacritics_lower(input: &str) -> String {
    input
        .to_lowercase()
        .chars()
        .map(|ch| match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

fn is_session_error(error: &str) -> bool {
    let normalized = strip_diacritics_lower(error);
    SESSION_ERRORS
        .iter()
        .any(|needle| normalized.contains(needle))
}

impl Manga {
    fn alt_title_list(&self) -> Vec<String> {
        let parsed: Vec<String> = match self.alt_titles.as_deref() {
            None | Some("") => Vec::new(),
            Some(raw) => serde_json::from_str::<Vec<Option<String>>>(raw).map_or_else(
                |_| raw.split(['\n', '|', ';']).map(str::to_owned).collect(),
                |items| items.into_iter().flatten().collect(),
            ),
        };
        let title_lower = self.title.to_lowercase();
        let mut seen = Vec::new();
        let mut result = Vec::new();
        for raw in self.title_original.iter().cloned().chain(parsed) {
            let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if cleaned.is_empty() {
                continue;
            }
            let lower = cleaned.to_lowercase();
            if lower == title_lower || seen.contains(&lower) {
                continue;
            }
            seen.push(lower);
            result.push(cleaned);
        }
        result
    }

    fn to_smanga(&self) -> SManga {
        let mut description = MarkdownDescription::default();
        description.description(self.description.as_deref());
        description.alt_titles(&self.alt_title_list(), "Títulos alternativos");
        let genres: Vec<&str> = self
            .kind
            .as_deref()
            .into_iter()
            .chain(
                self.genres
                    .as_deref()
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty()),
            )
            .collect();
        let genre = (!genres.is_empty()).then(|| genres.join(", "));
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.as_deref().and_then(resolve_base_url),
            author: self.author.clone(),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self.alt_title_list(),
            description: description.build(),
            genre,
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        }
    }

    fn to_chapters(&self) -> Vec<SChapter> {
        self.chapters
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|chapter| SChapter {
                url: chapter.id.to_string(),
                name: chapter_name(chapter),
                number: chapter
                    .number
                    .map(ext_common::metadata::chapter_number_string),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "Only the legacy chapter_number field requires f32"
                )]
                chapter_number: chapter.number.map_or(-1.0, |v| v as f32),
                date_upload: chapter.created_at.as_deref().map_or(0, parse_instant),
                ..SChapter::default()
            })
            .rev()
            .collect()
    }
}

fn chapter_name(chapter: &Chapter) -> String {
    if let Some(title) = chapter
        .title
        .as_deref()
        .filter(|title| !title.is_empty() && title.trim().parse::<f64>().is_err())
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
            let _formatted = write!(out, "%{byte:02X}");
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
        let _formatted = write!(url, "&q={}", query_encode(query));
    }
    let order = if sort.ascending { "ASC" } else { "DESC" };
    let _formatted = write!(
        url,
        "&sort={}&order={order}",
        query_encode(SORT_OPTIONS.get(index).unwrap_or(&SORT_OPTIONS[0]))
    );
    if with_filters {
        let _formatted = write!(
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

struct Credentials {
    email: String,
    password: String,
}

pub struct Roxinha {
    info: SourceInfo,
    net: Net,
    webview: Option<Arc<dyn WebView>>,
    credentials: Mutex<Credentials>,
    token: Mutex<Option<String>>,
}

impl Roxinha {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self::build(lang, net, None)
    }

    #[must_use]
    pub fn with_webview(lang: &str, net: Net, webview: Arc<dyn WebView>) -> Self {
        Self::build(lang, net, Some(webview))
    }

    fn build(lang: &str, net: Net, webview: Option<Arc<dyn WebView>>) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Roxinha".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: webview.is_none(),
                display_name: format!("Roxinha ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            webview,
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

    fn chapter_page_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/reader/{}", chapter.url)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        if self.webview.is_some() {
            return Vec::new();
        }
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

    fn login_required(&self) -> SourceError {
        let message = if self.webview.is_some() {
            LOGIN_MESSAGE
        } else {
            LOGIN_HINT
        };
        SourceError::Other(message.to_owned())
    }

    fn cached_token(&self) -> Option<String> {
        self.token.lock().ok().and_then(|guard| guard.clone())
    }

    async fn login_token(&self) -> Result<Option<String>, SourceError> {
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
            return Err(self.login_required());
        }
        let login: LoginResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(Some(login.token))
    }

    fn clear_token(&self) {
        if let Ok(mut guard) = self.token.lock() {
            *guard = None;
        }
    }

    async fn access_ticket(
        &self,
        chapter_url: &str,
        referer: &str,
        token: &str,
    ) -> Result<Option<String>, SourceError> {
        let request = Request::get(format!("{chapter_url}/access"))
            .header("Authorization", format!("Bearer {token}"))
            .header("Referer", referer);
        let response = self.net.send(request).await?;
        if (200..300).contains(&response.code) {
            let ticket: Ticket = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
            return Ok(Some(ticket.ticket));
        }
        let error = serde_json::from_slice::<ErrorResponse>(&response.body)
            .ok()
            .and_then(|parsed| parsed.error);
        if response.code == 401 {
            return Ok(None);
        }
        if response.code == 403 && error.as_deref().is_some_and(is_session_error) {
            return Ok(None);
        }
        if let Some(message) = error {
            return Err(SourceError::Other(message));
        }
        response.success()?;
        Ok(None)
    }

    async fn chapter_auth(
        &self,
        chapter_url: &str,
        referer: &str,
    ) -> Result<(String, String), SourceError> {
        let cached = self.cached_token();
        if let Some(token) = cached.as_deref()
            && let Some(ticket) = self.access_ticket(chapter_url, referer, token).await?
        {
            return Ok((token.to_owned(), ticket));
        }
        self.clear_token();
        let fresh = match &self.webview {
            Some(view) => {
                ext_common::webview::local_storage_item(view.as_ref(), BASE_URL, "token", 10_000)
                    .await?
                    .filter(|value| !value.is_empty() && Some(value) != cached.as_ref())
            }
            None => self.login_token().await?,
        };
        let Some(fresh) = fresh else {
            return Err(self.login_required());
        };
        let Some(ticket) = self.access_ticket(chapter_url, referer, &fresh).await? else {
            return Err(self.login_required());
        };
        if let Ok(mut guard) = self.token.lock() {
            *guard = Some(fresh.clone());
        }
        Ok((fresh, ticket))
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_manga(&self, id: &str) -> Result<Manga, SourceError> {
        self.get_json(&format!("{}/manga/{id}", Self::api_url("")))
            .await
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(BASE_URL)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        if url.host_str() != base_host.as_deref() {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        if segments.next() != Some("manga") {
            return Ok(None);
        }
        let Some(id) = segments
            .next()
            .and_then(|segment| segment.parse::<i32>().ok())
        else {
            return Ok(None);
        };
        let dto = self.fetch_manga(&id.to_string()).await?;
        let mut manga = dto.to_smanga();
        manga.initialized = true;
        Ok(Some(manga))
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
        if self.webview.is_none()
            && let PrefValue::Text(text) = value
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
        if let Ok(url) = Url::parse(query)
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
        let dto = self.fetch_manga(&manga.url).await?;
        let mut details = dto.to_smanga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: dto.to_chapters(),
            related: None,
        })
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
                .map(|chapter| Some(Self::chapter_page_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{}/manga/chapter/{}", Self::api_url(""), chapter.url);
        let referer = Self::chapter_page_url(chapter);
        let (token, ticket) = self.chapter_auth(&chapter_url, &referer).await?;
        let request = Request::get(&chapter_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("X-Chapter-Access", ticket)
            .header("Referer", referer);
        let response = self.net.send(request).await?.success()?;
        let details: ChapterDetails = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(details
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: resolve_base_url(&page),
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
        let chapter = |title: Option<&str>, number: Option<f64>| Chapter {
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
    fn parses_expanded_statuses_and_alt_titles() {
        assert_eq!(parse_status(Some("Lançamento")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Completo")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Cancelado")), STATUS_CANCELLED);
        assert_eq!(parse_status(Some("Hiato")), STATUS_ON_HIATUS);

        let manga = Manga {
            id: 7,
            title: "Main Title".to_owned(),
            cover: Some("/uploads/a.jpg".to_owned()),
            author: Some("Author".to_owned()),
            description: Some("Hello *world*".to_owned()),
            status: Some("em_andamento".to_owned()),
            genres: Some("Action,Drama, ".to_owned()),
            kind: Some("Manhwa".to_owned()),
            title_original: Some("Original  Title".to_owned()),
            alt_titles: Some(r#"["Main Title", "Alt One", "alt one"]"#.to_owned()),
            chapters: None,
        };
        let smanga = manga.to_smanga();
        assert_eq!(smanga.genre.as_deref(), Some("Manhwa, Action, Drama"));
        assert_eq!(
            smanga.thumbnail_url.as_deref(),
            Some("https://roxinha.online/uploads/a.jpg")
        );
        assert_eq!(
            smanga.description.as_deref(),
            Some("Hello \\*world\\*\n\n**Títulos alternativos:**\n- Original Title\n- Alt One")
        );
    }

    #[test]
    fn detects_session_errors_ignoring_diacritics() {
        assert!(is_session_error("Token inválido ou expirado"));
        assert!(is_session_error("Usuário inativo ou não encontrado"));
        assert!(!is_session_error("Capítulo bloqueado"));
    }
}
