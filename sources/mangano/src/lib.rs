#[cfg(target_arch = "wasm32")]
mod wasm;

mod queries;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

use crate::queries::{
    DETAILS_QUERY, LATEST_QUERY, POPULAR_QUERY, SEARCH_QUERY, TAG_QUERY, TAGS, VIEWER_QUERY,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-no.com";
const SOURCE_ID: i64 = 7_717_838_940_254_847_800;
const LOGIN_KEY: &str = "AIzaSyASnOvvLWrECQKNRI0R_82droxO1QMd4O8";
const LOGIN_URL: &str = "https://identitytoolkit.googleapis.com/v1";
const REFRESH_URL: &str = "https://securetoken.googleapis.com/v1";
const PREF_HIDE_LOCKED: &str = "hide_locked";
const PREF_EMAIL: &str = "email_pref";
const PREF_PASSWORD: &str = "password_pref";
const TOKEN_LIFETIME_MS: i64 = 60 * 60 * 1000;

static CURSOR: std::sync::LazyLock<Mutex<Option<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(None));

#[derive(Default)]
struct Prefs {
    hide_locked: bool,
    email: String,
    password: String,
    token: Option<String>,
    refresh: Option<String>,
    expires: i64,
}

pub struct Mangano {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
    login_failed: Mutex<bool>,
}

#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    data: Option<T>,
    #[serde(default)]
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

#[derive(Deserialize)]
struct Work {
    id: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "isCompleted")]
    is_completed: Option<bool>,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<CoverImage>,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    tags: Option<Vec<Tag>>,
    #[serde(default)]
    episodes: Option<Episodes>,
}

#[derive(Deserialize)]
struct CoverImage {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct User {
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct Tag {
    title: String,
}

#[derive(Deserialize)]
struct Episodes {
    edges: Vec<ChapterEdge>,
}

#[derive(Deserialize)]
struct ChapterEdge {
    node: ChapterNode,
}

#[derive(Deserialize)]
struct ChapterNode {
    id: String,
    title: String,
    #[serde(default)]
    number: Option<i32>,
    #[serde(default, rename = "salesInfo")]
    sales_info: Option<SalesInfo>,
    #[serde(default, rename = "purchasedByViewer")]
    purchased_by_viewer: Option<bool>,
    #[serde(default, rename = "canViewerSkipPaywall")]
    can_viewer_skip_paywall: Option<bool>,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct SalesInfo {
    #[serde(default, rename = "pagesChargedFrom")]
    pages_charged_from: Option<i32>,
}

impl ChapterNode {
    fn is_paid(&self) -> bool {
        self.purchased_by_viewer != Some(true) && self.can_viewer_skip_paywall != Some(true)
    }

    fn is_locked(&self) -> bool {
        self.is_paid()
            && self
                .sales_info
                .as_ref()
                .and_then(|sales| sales.pages_charged_from)
                == Some(0)
    }

    fn is_preview(&self) -> bool {
        self.is_paid()
            && self
                .sales_info
                .as_ref()
                .and_then(|sales| sales.pages_charged_from)
                .is_none_or(|pages| pages != 0)
    }

    fn to_schapter(&self) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        let preview = if self.is_preview() {
            "🔒 (Preview) "
        } else {
            ""
        };
        SChapter {
            url: self.id.clone(),
            name: format!("{lock}{preview}{}", self.title),
            chapter_number: self.number.map_or(-1.0, |number| {
                f32::from(i16::try_from(number).unwrap_or(i16::MAX))
            }),
            scanlator: None,
            date_upload: self.published_at.as_deref().map_or(0, parse_instant),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct PageInfo {
    #[serde(default, rename = "endCursor")]
    end_cursor: Option<String>,
    #[serde(default, rename = "hasNextPage")]
    has_next_page: bool,
}

#[derive(Deserialize)]
struct Edge {
    node: Option<Work>,
}

#[derive(Deserialize)]
struct PopularResponse {
    ranking: Ranking,
}

#[derive(Deserialize)]
struct Ranking {
    monthly2: Monthly,
}

#[derive(Deserialize)]
struct Monthly {
    edges: Vec<Edge>,
}

#[derive(Deserialize)]
struct SeriesResponse {
    #[serde(default, rename = "newWorks2")]
    new_works2: Option<NewWorks>,
    #[serde(default)]
    search: Option<NewWorks>,
}

#[derive(Deserialize)]
struct NewWorks {
    #[serde(default)]
    edges: Option<Vec<Edge>>,
    #[serde(default, rename = "pageInfo")]
    page_info: Option<PageInfo>,
}

#[derive(Deserialize)]
struct TagResponse {
    tag: TagWorks,
}

#[derive(Deserialize)]
struct TagWorks {
    works: NewWorks,
}

#[derive(Deserialize)]
struct NodeResponse {
    node: Option<Work>,
}

#[derive(Deserialize)]
struct ViewerResponse {
    node: Option<ViewerNode>,
}

#[derive(Deserialize)]
struct ViewerNode {
    #[serde(default, rename = "allPagesConnection")]
    all_pages: Option<AllPages>,
}

#[derive(Deserialize)]
struct AllPages {
    edges: Vec<ViewerEdge>,
}

#[derive(Deserialize)]
struct ViewerEdge {
    node: ViewerEdgeNode,
}

#[derive(Deserialize)]
struct ViewerEdgeNode {
    image: ViewerImage,
}

#[derive(Deserialize)]
struct ViewerImage {
    url: String,
}

#[derive(Deserialize)]
struct LoginResponse {
    #[serde(default, rename = "idToken")]
    id_token: Option<String>,
    #[serde(default, rename = "refreshToken")]
    refresh_token: Option<String>,
}

struct Tokens {
    id_token: String,
    refresh_token: Option<String>,
}

impl Mangano {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaNo".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaNo ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
            login_failed: Mutex::new(false),
        }
    }

    fn api_url(&self) -> String {
        format!(
            "{}/query",
            self.info.base_url.as_deref().unwrap_or(BASE_URL)
        )
    }

    async fn token(&self) -> Result<String, SourceError> {
        let (token, expires) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (prefs.token.clone(), prefs.expires)
        };
        if (self.now)() < expires
            && let Some(token) = token
        {
            return Ok(token);
        }
        let refresh = self
            .prefs
            .lock()
            .ok()
            .and_then(|prefs| prefs.refresh.clone());
        let tokens = match refresh {
            Some(refresh) => match self.refresh(&refresh).await {
                Some(tokens) => tokens,
                None => self.fallback_token().await?,
            },
            None => self.fallback_token().await?,
        };
        {
            let mut prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            prefs.token = Some(tokens.id_token.clone());
            prefs.refresh.clone_from(&tokens.refresh_token);
            prefs.expires = (self.now)().saturating_add(TOKEN_LIFETIME_MS);
        }
        Ok(tokens.id_token)
    }

    async fn fallback_token(&self) -> Result<Tokens, SourceError> {
        if let Some(tokens) = self.login().await? {
            return Ok(tokens);
        }
        self.secure_token().await
    }

    async fn login(&self) -> Result<Option<Tokens>, SourceError> {
        let (email, password) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (prefs.email.clone(), prefs.password.clone())
        };
        if email.is_empty() || password.is_empty() {
            return Ok(None);
        }
        let body = format!(
            "{{\"email\":{},\"password\":{},\"returnSecureToken\":true}}",
            json_string(&email),
            json_string(&password)
        );
        let url = format!("{LOGIN_URL}/accounts:signInWithPassword?key={LOGIN_KEY}");
        let response = self.net.send(post(&url, body)).await?;
        if !response.is_success() {
            if let Ok(mut failed) = self.login_failed.lock() {
                *failed = true;
            }
            return Ok(None);
        }
        Ok(login_tokens(&response.text()))
    }

    async fn refresh(&self, refresh_token: &str) -> Option<Tokens> {
        let body = format!(
            "{{\"grant_type\":\"refresh_token\",\"refresh_token\":{}}}",
            json_string(refresh_token)
        );
        let url = format!("{REFRESH_URL}/token?key={LOGIN_KEY}");
        let response = self.net.send(post(&url, body)).await.ok()?;
        if !response.is_success() {
            return None;
        }
        login_tokens(&response.text())
    }

    async fn secure_token(&self) -> Result<Tokens, SourceError> {
        let url = format!("{LOGIN_URL}/accounts:signUp?key={LOGIN_KEY}");
        let response = self
            .net
            .send(post(&url, "{\"returnSecureToken\":true}".to_owned()))
            .await?
            .success()?;
        login_tokens(&response.text())
            .ok_or_else(|| SourceError::Other("missing token in sign-up response".to_owned()))
    }

    async fn api_headers(&self) -> Result<Vec<(String, String)>, SourceError> {
        Ok(vec![(
            "Authorization".to_owned(),
            format!("Bearer {}", self.token().await?),
        )])
    }

    async fn post_query(
        &self,
        operation: &str,
        query: &str,
        variables: Option<String>,
    ) -> Result<Value, SourceError> {
        let headers = self.api_headers().await?;
        let mut request = post(&self.api_url(), graphql_body(operation, query, variables));
        for (name, value) in headers {
            request = request.header(&name, &value);
        }
        let response = self.net.send(request).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn decode<T: DeserializeOwned>(value: Value) -> Result<T, SourceError> {
        let envelope: Envelope<Value> =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        let errors = envelope.errors.map_or_else(String::new, |errors| {
            errors
                .into_iter()
                .map(|error| error.message)
                .collect::<Vec<_>>()
                .join("\n")
        });
        let Some(data) = envelope.data else {
            return Err(SourceError::Other(if errors.is_empty() {
                "GraphQL response is missing the 'data' field".to_owned()
            } else {
                errors
            }));
        };
        let decoded: T =
            serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))?;
        if !errors.is_empty() {
            return Err(SourceError::Other(errors));
        }
        Ok(decoded)
    }

    fn set_cursor(cursor: Option<String>) {
        if let Ok(mut current) = CURSOR.lock() {
            *current = cursor;
        }
    }

    fn current_cursor() -> Option<String> {
        CURSOR.lock().ok().and_then(|cursor| cursor.clone())
    }

    fn series_page(response: SeriesResponse) -> MangasPage {
        let Some(works) = response.new_works2.or(response.search) else {
            return MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            };
        };
        let page_info = works.page_info.unwrap_or(PageInfo {
            end_cursor: None,
            has_next_page: false,
        });
        Self::set_cursor(page_info.end_cursor);
        MangasPage {
            mangas: works
                .edges
                .unwrap_or_default()
                .into_iter()
                .filter_map(|edge| edge.node.map(to_smanga))
                .collect(),
            has_next_page: page_info.has_next_page,
        }
    }
}

fn post(url: &str, body: String) -> Request {
    Request::post(url, body.into_bytes())
        .header("Content-Type", "application/json")
        .header("X-Requested-With", "XMLHttpRequest")
}

fn login_tokens(body: &str) -> Option<Tokens> {
    let response: LoginResponse = serde_json::from_str(body).ok()?;
    Some(Tokens {
        id_token: response.id_token?,
        refresh_token: response.refresh_token,
    })
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn graphql_body(operation: &str, query: &str, variables: Option<String>) -> String {
    match variables {
        Some(variables) => format!(
            "{{\"operationName\":{},\"query\":{},\"variables\":{variables}}}",
            json_string(operation),
            json_string(query)
        ),
        None => format!(
            "{{\"operationName\":{},\"query\":{}}}",
            json_string(operation),
            json_string(query)
        ),
    }
}

fn image_path_segment(url: &str) -> Option<String> {
    let path = url.split('#').next().unwrap_or(url);
    let path = path.split('?').next().unwrap_or(path);
    let segment = path.rsplit('/').next()?;
    Some(percent_decode(segment))
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |instant| instant.timestamp_millis())
}

fn to_smanga(work: Work) -> SManga {
    SManga {
        url: work.id.clone(),
        title: Some(work.title),
        thumbnail_url: work
            .cover_image
            .and_then(|cover| cover.url)
            .and_then(|url| image_path_segment(&url)),
        author: work.user.and_then(|user| user.display_name),
        artist: None,
        description: work.description,
        genre: work.tags.map(|tags| {
            tags.into_iter()
                .map(|tag| tag.title)
                .collect::<Vec<_>>()
                .join(", ")
        }),
        status: if work.is_completed == Some(true) {
            2
        } else {
            1
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

#[async_trait]
impl Source for Mangano {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "人気のタグ".to_owned(),
            values: TAGS.iter().map(|tag| (*tag).to_owned()).collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self
            .prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
        Ok(vec![
            Preference::SwitchPreference {
                key: Some(PREF_HIDE_LOCKED.to_owned()),
                title: Some("Hide Locked Chapters".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(prefs.hide_locked),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(PREF_EMAIL.to_owned()),
                title: Some("E-Mail".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: if prefs.email.is_empty() {
                    None
                } else {
                    Some(prefs.email.clone())
                },
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_PASSWORD.to_owned()),
                title: Some("Password".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: if prefs.password.is_empty() {
                    None
                } else {
                    Some(prefs.password.clone())
                },
                default: None,
                dialog_title: None,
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
                (0, PrefValue::Bool(value)) => prefs.hide_locked = value,
                (1, PrefValue::Text(value)) => {
                    prefs.email = value;
                    prefs.token = None;
                    prefs.refresh = None;
                    prefs.expires = 0;
                }
                (2, PrefValue::Text(value)) => {
                    prefs.password = value;
                    prefs.token = None;
                    prefs.refresh = None;
                    prefs.expires = 0;
                }
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let value = self
            .post_query("RankingsMonthly", POPULAR_QUERY, None)
            .await?;
        let response: PopularResponse = Self::decode(value)?;
        Ok(MangasPage {
            mangas: response
                .ranking
                .monthly2
                .edges
                .into_iter()
                .filter_map(|edge| edge.node.map(to_smanga))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::set_cursor(None);
        }
        let variables = Self::current_cursor().map_or_else(
            || "{}".to_owned(),
            |cursor| format!("{{\"after\":{}}}", json_string(&cursor)),
        );
        let value = self
            .post_query("NewWorks", LATEST_QUERY, Some(variables))
            .await?;
        let response: SeriesResponse = Self::decode(value)?;
        Ok(Self::series_page(response))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::set_cursor(None);
        }
        if !query.trim().is_empty() {
            let name = Self::current_cursor().map_or_else(String::new, |cursor| {
                format!(",\"after\":{}", json_string(&cursor))
            });
            let variables = format!("{{\"keyword\":{}{name}}}", json_string(query));
            let value = self
                .post_query("Search", SEARCH_QUERY, Some(variables))
                .await?;
            let response: SeriesResponse = Self::decode(value)?;
            return Ok(Self::series_page(response));
        }

        let mut tag_index = 0usize;
        for change in filters {
            if let Ok(position) = usize::try_from(change.position)
                && position == 0
                && let Some(state) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
            {
                tag_index = state;
            }
        }
        let title = TAGS.get(tag_index).copied().unwrap_or(TAGS[0]);
        let after = Self::current_cursor().map_or_else(String::new, |cursor| {
            format!(",\"after\":{}", json_string(&cursor))
        });
        let variables = format!("{{\"title\":{},\"first\":100{after}}}", json_string(title));
        let value = self.post_query("Tag", TAG_QUERY, Some(variables)).await?;
        let response: TagResponse = Self::decode(value)?;
        Self::set_cursor(
            response
                .tag
                .works
                .page_info
                .as_ref()
                .and_then(|info| info.end_cursor.clone()),
        );
        Ok(MangasPage {
            mangas: response
                .tag
                .works
                .edges
                .unwrap_or_default()
                .into_iter()
                .filter_map(|edge| edge.node.map(to_smanga))
                .collect(),
            has_next_page: response
                .tag
                .works
                .page_info
                .is_some_and(|info| info.has_next_page),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let variables = format!("{{\"id\":{}}}", json_string(&manga.url));
        let value = self
            .post_query("MangaDetails", DETAILS_QUERY, Some(variables))
            .await?;
        let response: NodeResponse = Self::decode(value)?;
        let work = response
            .node
            .ok_or_else(|| SourceError::Other("missing work".to_owned()))?;
        let hide_locked = self.prefs.lock().is_ok_and(|prefs| prefs.hide_locked);
        let episodes = work
            .episodes
            .as_ref()
            .ok_or_else(|| SourceError::Other("missing episodes".to_owned()))?;
        let mut chapters: Vec<SChapter> = episodes
            .edges
            .iter()
            .filter(|edge| !hide_locked || (!edge.node.is_locked() && !edge.node.is_preview()))
            .map(|edge| edge.node.to_schapter())
            .collect();
        chapters.reverse();
        let mut details = to_smanga(work);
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let variables = format!("{{\"id\":{}}}", json_string(&chapter.url));
        let value = self
            .post_query("GetEpisode", VIEWER_QUERY, Some(variables))
            .await?;
        let response: ViewerResponse = Self::decode(value)?;
        let edges = response
            .node
            .and_then(|node| node.all_pages)
            .map_or_else(Vec::new, |pages| pages.edges);
        if edges.is_empty() {
            if self.login_failed.lock().is_ok_and(|failed| *failed) {
                return Err(SourceError::Other("Invalid E-Mail or Password".to_owned()));
            }
            return Err(SourceError::Other(
                "Enter your credentials in Settings and purchase this chapter to read.".to_owned(),
            ));
        }
        Ok(edges
            .into_iter()
            .enumerate()
            .filter_map(|(index, edge)| {
                let image_url = image_path_segment(&edge.node.image.url)?;
                Some(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect())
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

impl Mangano {
    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/works/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/episodes/{}", chapter.url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphql_bodies_keep_the_kotlin_key_order() {
        assert_eq!(
            graphql_body("RankingsMonthly", "query X", None),
            "{\"operationName\":\"RankingsMonthly\",\"query\":\"query X\"}"
        );
        assert_eq!(
            graphql_body(
                "Tag",
                "query X",
                Some("{\"title\":\"日常\",\"first\":100}".to_owned())
            ),
            "{\"operationName\":\"Tag\",\"query\":\"query X\",\"variables\":{\"title\":\"日常\",\"first\":100}}"
        );
    }

    #[test]
    fn image_urls_use_the_decoded_last_segment() {
        assert_eq!(
            image_path_segment("https://cdn.example/scale/abc/height={height}/https%3A%2F%2Fimg.example%2FCOVER%2Fid").as_deref(),
            Some("https://img.example/COVER/id")
        );
        assert_eq!(
            image_path_segment("https://img.example/EPISODE_PAGE/id").as_deref(),
            Some("id")
        );
    }

    #[test]
    fn chapter_names_mark_locked_and_preview_episodes() {
        let locked = ChapterNode {
            id: "1".to_owned(),
            title: "Ch.1".to_owned(),
            number: Some(1),
            sales_info: Some(SalesInfo {
                pages_charged_from: Some(0),
            }),
            purchased_by_viewer: Some(false),
            can_viewer_skip_paywall: Some(false),
            published_at: None,
        };
        assert_eq!(locked.to_schapter().name, "🔒 Ch.1");
        let preview = ChapterNode {
            sales_info: Some(SalesInfo {
                pages_charged_from: Some(2),
            }),
            ..locked
        };
        assert_eq!(preview.to_schapter().name, "🔒 (Preview) Ch.1");
    }
}
