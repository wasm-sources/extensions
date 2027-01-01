#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod queries;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::dto::{
    ComicDataResponse, GraphQlEnvelope, SearchResponse, SeriesResponse, ViewerResponse,
};
use crate::queries::{CHAPTER_QUERY, COMIC_QUERY, SEARCH_QUERY, SERIES_QUERY, VOLUME_QUERY};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

static CURSOR: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));

const BASE_URL: &str = "https://emaqi.com";
const API_URL: &str = "https://api.emaqi.com/graphql";
const LOGIN_URL: &str = "https://identitytoolkit.googleapis.com/v1/accounts:signInWithPassword";
const REFRESH_URL: &str = "https://securetoken.googleapis.com/v1/token";
const LOGIN_KEY: &str = "AIzaSyC6NaQ5vOOartIGTPJHGgSP1OBjpSNKrZo";
const SEARCH_LIMIT: i32 = 50;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const EMAIL_PREF_KEY: &str = "email_pref";
const PASSWORD_PREF_KEY: &str = "password_pref";

pub struct Emaqi {
    info: SourceInfo,
    net: Net,
    now: Clock,
    preferences: Mutex<Preferences>,
    login_failed: Mutex<bool>,
}

#[derive(Default)]
struct Preferences {
    hide_locked: bool,
    email: String,
    password: String,
    token: Option<String>,
    refresh: String,
    expires: i64,
}

#[derive(Serialize)]
struct Body<'a, V> {
    #[serde(rename = "operationName")]
    operation_name: &'a str,
    query: &'a str,
    variables: V,
}

#[derive(Serialize)]
struct SeriesVariables<'a> {
    slug: &'a str,
    #[serde(rename = "mangaAfter", skip_serializing_if = "Option::is_none")]
    manga_after: Option<&'a str>,
}

#[derive(Serialize)]
struct SearchVariables {
    input: SearchInput,
}

#[derive(Serialize)]
struct SearchInput {
    keyword: String,
    #[serde(rename = "tagSlugGroups")]
    tag_slug_groups: Vec<TagGroup>,
    page: i32,
    limit: i32,
}

#[derive(Serialize)]
struct TagGroup {
    #[serde(rename = "tagSlugs")]
    tag_slugs: Vec<String>,
}

#[derive(Serialize)]
struct DetailsVariables<'a> {
    #[serde(rename = "comicId")]
    comic_id: &'a str,
}

#[derive(Serialize)]
struct ChapterViewerVariables<'a> {
    #[serde(rename = "comicId")]
    comic_id: &'a str,
    #[serde(rename = "chapterNumber")]
    chapter_number: i32,
}

#[derive(Serialize)]
struct VolumeViewerVariables<'a> {
    #[serde(rename = "comicId")]
    comic_id: &'a str,
    #[serde(rename = "volumeNumber")]
    volume_number: i32,
}

#[derive(Serialize)]
struct LoginRequestBody<'a> {
    email: &'a str,
    password: &'a str,
    #[serde(rename = "returnSecureToken")]
    return_secure_token: bool,
}

#[derive(Serialize)]
struct RefreshRequestBody<'a> {
    #[serde(rename = "grant_type")]
    grant_type: &'a str,
    #[serde(rename = "refresh_token")]
    refresh_token: &'a str,
}

#[derive(serde::Deserialize)]
struct LoginResponse {
    #[serde(alias = "id_token")]
    id_token: String,
    #[serde(alias = "refresh_token")]
    refresh_token: String,
}

impl Emaqi {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 3_383_118_804_501_081_522,
                name: "emaqi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("emaqi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            preferences: Mutex::new(Preferences::default()),
            login_failed: Mutex::new(false),
        }
    }

    fn hide_locked(&self) -> bool {
        self.preferences.lock().is_ok_and(|guard| guard.hide_locked)
    }

    fn store_cursor(cursor: Option<String>) {
        if let Ok(mut guard) = CURSOR.lock() {
            *guard = cursor;
        }
    }

    fn cursor() -> Option<String> {
        CURSOR.lock().ok().and_then(|guard| guard.clone())
    }

    async fn graphql<V: Serialize>(
        &self,
        query: &str,
        operation_name: &str,
        variables: V,
    ) -> Result<Request, SourceError> {
        let body = serde_json::to_vec(&Body {
            operation_name,
            query,
            variables,
        })
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut request = Request::post(API_URL, body).header("Content-Type", "application/json");
        if let Some(token) = self.get_token().await {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        Ok(request)
    }

    async fn post_graphql<V: Serialize, T: DeserializeOwned>(
        &self,
        query: &str,
        operation_name: &str,
        variables: V,
    ) -> Result<T, SourceError> {
        let request = self.graphql(query, operation_name, variables).await?;
        let response = self.net.send(request).await?.success()?;
        parse_graphql(&response)
    }

    async fn get_token(&self) -> Option<String> {
        if self.login_failed.lock().is_ok_and(|failed| *failed) {
            return None;
        }
        if let Ok(guard) = self.preferences.lock()
            && (self.now)() < guard.expires
        {
            return guard.token.clone();
        }
        self.fetch_token().await
    }

    async fn login(&self) -> Option<LoginResponse> {
        let (email, password) = {
            let guard = self.preferences.lock().ok()?;
            (guard.email.clone(), guard.password.clone())
        };
        if email.is_empty() || password.is_empty() {
            return None;
        }
        let url = format!("{LOGIN_URL}?key={LOGIN_KEY}");
        let body = serde_json::to_vec(&LoginRequestBody {
            email: &email,
            password: &password,
            return_secure_token: true,
        })
        .ok()?;
        let response = self
            .net
            .send(Request::post(url, body).header("Content-Type", "application/json"))
            .await
            .ok()?;
        if !response.is_success() {
            if let Ok(mut guard) = self.login_failed.lock() {
                *guard = true;
            }
            return None;
        }
        serde_json::from_str(&response.text()).ok()
    }

    async fn refresh(&self, refresh_token: &str) -> Option<LoginResponse> {
        let url = format!("{REFRESH_URL}?key={LOGIN_KEY}");
        let body = serde_json::to_vec(&RefreshRequestBody {
            grant_type: "refresh_token",
            refresh_token,
        })
        .ok()?;
        let response = self
            .net
            .send(Request::post(url, body).header("Content-Type", "application/json"))
            .await
            .ok()?;
        if !response.is_success() {
            return None;
        }
        serde_json::from_str(&response.text()).ok()
    }

    async fn fetch_token(&self) -> Option<String> {
        let refresh_token = {
            let guard = self.preferences.lock().ok()?;
            guard.refresh.clone()
        };
        let tokens = if refresh_token.is_empty() {
            self.login().await
        } else {
            self.refresh(&refresh_token).await.or(self.login().await)
        }?;
        if let Ok(mut guard) = self.preferences.lock() {
            guard.token = Some(tokens.id_token.clone());
            guard.refresh = tokens.refresh_token;
            guard.expires = (self.now)() + 3_600_000;
        }
        Some(tokens.id_token)
    }

    async fn mangas_page(&self, slug: &str, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::store_cursor(None);
        }
        let cursor = Self::cursor();
        let result: SeriesResponse = self
            .post_graphql(
                SERIES_QUERY,
                "FetchHomeSection",
                SeriesVariables {
                    slug,
                    manga_after: cursor.as_deref(),
                },
            )
            .await?;
        let conn = result.home_section.manga_conn;
        Self::store_cursor(Some(conn.page_info.end_cursor.clone()));
        Ok(MangasPage {
            mangas: conn
                .edges
                .iter()
                .map(|edge| edge.node.comic.to_smanga())
                .collect(),
            has_next_page: conn.page_info.has_next_page,
        })
    }

    async fn comic_data(&self, comic_id: &str) -> Result<ComicDataResponse, SourceError> {
        self.post_graphql(COMIC_QUERY, "FetchComicData", DetailsVariables { comic_id })
            .await
    }
}

fn parse_graphql<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    let envelope: GraphQlEnvelope<T> = serde_json::from_str(&response.text())
        .map_err(|error| SourceError::Other(format!("graphql: {error}")))?;
    if let Some(errors) = envelope.errors.filter(|errors| !errors.is_empty()) {
        let message = errors
            .iter()
            .map(|error| error.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(SourceError::Other(message));
    }
    envelope.data.ok_or_else(|| {
        SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
    })
}

fn memo_str(
    memo: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<String, SourceError> {
    memo.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("missing memo {key}")))
}

fn memo_int(
    memo: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<i32, SourceError> {
    memo.get(key)
        .and_then(serde_json::Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| SourceError::Other(format!("missing memo {key}")))
}

#[async_trait]
impl Source for Emaqi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let (hide_locked, email, password) = self.preferences.lock().map_or_else(
            |_| (false, String::new(), String::new()),
            |guard| {
                (
                    guard.hide_locked,
                    guard.email.clone(),
                    guard.password.clone(),
                )
            },
        );
        Ok(vec![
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
                current_value: Some(email).filter(|value| !value.is_empty()),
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
                current_value: Some(password).filter(|value| !value.is_empty()),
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
        if let Ok(mut guard) = self.preferences.lock() {
            match (position, value) {
                (0, PrefValue::Bool(value)) => guard.hide_locked = value,
                (1, PrefValue::Text(value)) => {
                    guard.email = value;
                    guard.token = None;
                    guard.refresh.clear();
                    guard.expires = 0;
                    if let Ok(mut failed) = self.login_failed.lock() {
                        *failed = false;
                    }
                }
                (2, PrefValue::Text(value)) => {
                    guard.password = value;
                    guard.token = None;
                    guard.refresh.clear();
                    guard.expires = 0;
                    if let Ok(mut failed) = self.login_failed.lock() {
                        *failed = false;
                    }
                }
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.mangas_page("this-week-s-bestsellers", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.mangas_page("hot-release", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres: Vec<String> = filters
            .iter()
            .filter(|change| change.position == 0)
            .filter_map(|change| change.group_change.as_deref())
            .filter(|inner| inner.check_box_state == Some(true))
            .filter_map(|inner| usize::try_from(inner.position).ok())
            .filter_map(filters::genre_value)
            .map(str::to_owned)
            .collect();
        let or_mode = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            == Some(1);
        let tag_slug_groups = if or_mode {
            vec![TagGroup { tag_slugs: genres }]
        } else {
            genres
                .into_iter()
                .map(|slug| TagGroup {
                    tag_slugs: vec![slug],
                })
                .collect()
        };
        let result: SearchResponse = self
            .post_graphql(
                SEARCH_QUERY,
                "Search",
                SearchVariables {
                    input: SearchInput {
                        keyword: query.to_owned(),
                        tag_slug_groups,
                        page,
                        limit: SEARCH_LIMIT,
                    },
                },
            )
            .await?;
        let mangas: Vec<SManga> = result
            .search
            .iter()
            .map(crate::dto::Comic::to_smanga)
            .collect();
        let has_next_page = mangas.len() == usize::try_from(SEARCH_LIMIT).unwrap_or(0);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic_id = manga.url.split('#').next().unwrap_or(&manga.url).to_owned();
        let result = self.comic_data(&comic_id).await?;
        let comic = result.comic_volumes.comic;
        let hide_locked = self.hide_locked();
        let mut chapters: Vec<SChapter> = result
            .chapters
            .iter()
            .filter(|chapter| !hide_locked || !chapter.is_locked())
            .map(|chapter| chapter.to_schapter(&comic.slug))
            .collect();
        chapters.reverse();
        let mut volumes: Vec<SChapter> = result
            .comic_volumes
            .volumes
            .iter()
            .filter(|volume| !hide_locked || !volume.is_locked())
            .map(|volume| volume.to_schapter(&comic.slug))
            .collect();
        volumes.reverse();
        chapters.extend(volumes);
        Ok(MangaUpdate {
            manga: comic.to_smanga(),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = match manga {
            Some(manga) => Some(format!(
                "{BASE_URL}/manga/{}",
                memo_str(&manga.memo, "slug")?
            )),
            None => None,
        };
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let slug = memo_str(&chapter.memo, "slug")?;
                let kind = memo_str(&chapter.memo, "type")?;
                if kind == "volume" {
                    Ok(Some(format!("{BASE_URL}/reader/{slug}")))
                } else {
                    Ok(Some(format!(
                        "{BASE_URL}/reader/{slug}?type=chapter&chapter={}",
                        chapter.url
                    )))
                }
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let comic_id = memo_str(&chapter.memo, "comicId")?;
        let kind = memo_str(&chapter.memo, "type")?;
        let request = if kind == "volume" {
            self.graphql(
                VOLUME_QUERY,
                "FetchMangaContents",
                VolumeViewerVariables {
                    comic_id: &comic_id,
                    volume_number: memo_int(&chapter.memo, "volumeNumber")?,
                },
            )
            .await?
        } else {
            let number = chapter
                .url
                .parse::<i32>()
                .map_err(|error| SourceError::Other(format!("invalid chapter number: {error}")))?;
            self.graphql(
                CHAPTER_QUERY,
                "FetchChapterContents",
                ChapterViewerVariables {
                    comic_id: &comic_id,
                    chapter_number: number,
                },
            )
            .await?
        };
        let response = self.net.send(request).await?.success()?;
        let viewer: ViewerResponse = parse_graphql(&response)?;
        let Some(contents) = viewer.chapter.contents else {
            return Err(credentials_error());
        };
        if contents
            .get("pages")
            .and_then(serde_json::Value::as_array)
            .is_none_or(Vec::is_empty)
        {
            return Err(credentials_error());
        }
        Err(SourceError::Unsupported)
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
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let raw = self.image_url(page).await?;
        let url: String = raw.split('#').next().unwrap_or(&raw).to_owned();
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

fn credentials_error() -> SourceError {
    SourceError::Other(
        "Enter your credentials in Settings and purchase this chapter to read.".to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_body_omits_a_null_cursor() {
        let body = serde_json::to_string(&Body {
            operation_name: "FetchHomeSection",
            query: SERIES_QUERY,
            variables: SeriesVariables {
                slug: "hot-release",
                manga_after: None,
            },
        })
        .expect("body");
        assert!(body.contains(r#""variables":{"slug":"hot-release"}"#));
    }

    #[test]
    fn series_body_keeps_the_cursor() {
        let body = serde_json::to_string(&Body {
            operation_name: "FetchHomeSection",
            query: SERIES_QUERY,
            variables: SeriesVariables {
                slug: "hot-release",
                manga_after: Some("abc"),
            },
        })
        .expect("body");
        assert!(body.contains(r#""mangaAfter":"abc""#));
    }

    #[test]
    fn search_body_shape() {
        let body = serde_json::to_string(&Body {
            operation_name: "Search",
            query: SEARCH_QUERY,
            variables: SearchVariables {
                input: SearchInput {
                    keyword: "love".to_owned(),
                    tag_slug_groups: Vec::new(),
                    page: 1,
                    limit: SEARCH_LIMIT,
                },
            },
        })
        .expect("body");
        assert!(body.ends_with(
            r#""variables":{"input":{"keyword":"love","tagSlugGroups":[],"page":1,"limit":50}}}"#
        ));
    }
}
