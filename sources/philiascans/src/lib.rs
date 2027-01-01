#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;
use url::Url;

use crate::dto::{
    ChapterResponse, DetailsResponse, DrmResponse, OpenResponse, PageKeys, SeriesResponse,
    TokenResponse, ViewerResponse,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://philiascans.org";
const API_URL: &str = "https://philiascans.org/api";
const TOKEN_SKEW_MS: i64 = 60_000;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";

pub struct XorKeystreamSource {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: std::sync::Mutex<bool>,
    token: Mutex<Option<CachedToken>>,
}

struct CachedToken {
    token: String,
    expires_at_ms: i64,
}

impl XorKeystreamSource {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_404_809_838_386_240_671,
                name: "Philia Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Philia Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: std::sync::Mutex::new(false),
            token: Mutex::new(None),
        }
    }

    fn base() -> Result<Url, SourceError> {
        Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        parse(&response)
    }

    async fn list(&self, query: &ListRequest<'_>) -> Result<MangasPage, SourceError> {
        let url = list_url(query);
        let response: SeriesResponse = self.get_json(url).await?;
        let base = Self::base()?;
        Ok(MangasPage {
            mangas: response
                .items
                .iter()
                .map(|item| item.to_smanga(&base))
                .collect(),
            has_next_page: response.has_next_page(),
        })
    }

    async fn chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let hide_locked = self.hide_locked();
        let response: ChapterResponse = self
            .get_json(format!("{API_URL}/manga/{slug}/chapters"))
            .await?;
        Ok(response
            .items
            .iter()
            .filter(|item| !hide_locked || !item.is_locked())
            .map(|item| item.to_schapter(slug))
            .collect())
    }

    async fn reader_token(&self, force_refresh: bool) -> Result<String, SourceError> {
        let mut guard = self.token.lock().await;
        let now = (self.now)();
        if !force_refresh
            && let Some(cached) = guard.as_ref()
            && cached.expires_at_ms - now > TOKEN_SKEW_MS
        {
            return Ok(cached.token.clone());
        }
        let response = self
            .net
            .send(
                Request::post(format!("{API_URL}/reader/access-token"), Vec::new())
                    .header("Accept", "application/json"),
            )
            .await?;
        if !response.is_success() {
            return Err(reader_error(response.code));
        }
        let parsed: TokenResponse = parse(&response)?;
        *guard = Some(CachedToken {
            token: parsed.token.clone(),
            expires_at_ms: parsed.expires_at.saturating_mul(1000),
        });
        drop(guard);
        Ok(parsed.token)
    }

    async fn fetch_page_keys(
        &self,
        chapter_id: i32,
        token: String,
    ) -> Result<(String, PageKeys), SourceError> {
        let url = format!("{API_URL}/chapters/{chapter_id}/page-keys");
        let response = self.net.send(reader_get(&url, &token)).await?;
        if response.code == 404 {
            let refreshed = self.reader_token(true).await?;
            let retried = self
                .net
                .send(reader_get(&url, &refreshed))
                .await?
                .success()?;
            return Ok((refreshed, parse(&retried)?));
        }
        if !response.is_success() {
            return Err(reader_error(response.code));
        }
        Ok((token, parse(&response)?))
    }

    async fn open_chapter(
        &self,
        chapter_id: i32,
        token: &str,
    ) -> Result<(Option<String>, Option<String>), SourceError> {
        let open: OpenResponse = self
            .net
            .send(reader_post(
                &format!("{API_URL}/chapters/{chapter_id}/open"),
                token,
            ))
            .await?
            .success()
            .and_then(|response| parse(&response))?;
        let drm_url = format!(
            "{API_URL}/chapters/{chapter_id}/get-drm?session={}",
            encode(&open.session_id)
        );
        let drm = self.net.send(reader_get(&drm_url, token)).await?;
        let payload_b = if drm.is_success() {
            parse::<DrmResponse>(&drm)?.payload_b
        } else {
            None
        };
        Ok((open.payload_a, payload_b))
    }
}

fn reader_get(url: &str, token: &str) -> Request {
    Request::get(url.to_owned())
        .header("Accept", "application/json")
        .header("X-Reader-Access-Token", token)
}

fn reader_post(url: &str, token: &str) -> Request {
    Request::post(url.to_owned(), Vec::new())
        .header("Accept", "application/json")
        .header("X-Reader-Access-Token", token)
}

fn parse<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_str(&response.text())
        .map_err(|error| SourceError::Other(format!("json: {error}")))
}

fn reader_error(code: u16) -> SourceError {
    match code {
        429 => SourceError::Other(
            "Rate limited by Philia Scans. Wait a moment and try again.".to_owned(),
        ),
        401 => SourceError::Other("Log in via WebView to renew access.".to_owned()),
        code => SourceError::Http { code },
    }
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || "-._~!$'()*+,;=:@/?".contains(ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

struct ListRequest<'a> {
    page: i32,
    query: &'a str,
    sort: &'a str,
    order: &'a str,
    types: &'a [String],
    statuses: &'a [String],
    genres: &'a [String],
}

fn list_url(request: &ListRequest<'_>) -> String {
    let mut url = format!("{API_URL}/manga?page={}&perPage=20", request.page);
    if !request.query.trim().is_empty() {
        let _formatted = write!(url, "&q={}", encode(request.query));
    }
    if !request.sort.is_empty() {
        let _formatted = write!(url, "&orderby={}", encode(request.sort));
    }
    if !request.order.is_empty() {
        let _formatted = write!(url, "&order={}", encode(request.order));
    }
    for value in request.types {
        let _formatted = write!(url, "&types={}", encode(value));
    }
    for value in request.statuses {
        let _formatted = write!(url, "&statuses={}", encode(value));
    }
    for value in request.genres {
        let _formatted = write!(url, "&genres={}", encode(value));
    }
    url
}

fn checked_indexes(changes: &[FilterChange], position: i32) -> Vec<usize> {
    changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|inner| inner.check_box_state == Some(true))
        .filter_map(|inner| usize::try_from(inner.position).ok())
        .collect()
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for XorKeystreamSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = filters::filter_list(None);
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: Some("Hide chapters that require coins to read.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = value;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&ListRequest {
            page,
            query: "",
            sort: filters::value_at(filters::SORTS, 2),
            order: "desc",
            types: &[],
            statuses: &[],
            genres: &[],
        })
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&ListRequest {
            page,
            query: "",
            sort: "",
            order: "desc",
            types: &[],
            statuses: &[],
            genres: &[],
        })
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters::value_at(filters::SORTS, select_state(filters, 1));
        let order = filters::value_at(filters::ORDERS, select_state(filters, 2));
        let types = checked_indexes(filters, 3)
            .into_iter()
            .map(|index| filters::value_at(filters::TYPES, index).to_owned())
            .collect::<Vec<_>>();
        let statuses = checked_indexes(filters, 4)
            .into_iter()
            .map(|index| filters::value_at(filters::STATUSES, index).to_owned())
            .collect::<Vec<_>>();
        let genres = checked_indexes(filters, 5)
            .into_iter()
            .map(|index| index.to_string())
            .collect::<Vec<_>>();
        self.list(&ListRequest {
            page,
            query,
            sort,
            order,
            types: &types,
            statuses: &statuses,
            genres: &genres,
        })
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if details {
            let base = Self::base()?;
            let parsed: DetailsResponse = self
                .get_json(format!("{API_URL}/manga/{}", manga.url))
                .await?;
            let mut updated = parsed.to_smanga(&base);
            updated.url.clone_from(&manga.url);
            updated
        } else {
            manga
        };
        let updated_chapters = if chapters_requested {
            self.chapter_list(&updated_manga.url).await?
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/series/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let parts: Vec<&str> = chapter.url.split('/').collect();
        let manga_slug = parts.first().copied().unwrap_or("");
        let chapter_slug = parts.last().copied().unwrap_or("");
        let viewer: ViewerResponse = self
            .get_json(format!(
                "{API_URL}/manga/{manga_slug}/chapters/{chapter_slug}"
            ))
            .await?;
        if !viewer.has_access {
            return Err(SourceError::Other(
                "Log in via WebView and purchase this chapter to read.".to_owned(),
            ));
        }
        let token = self.reader_token(false).await?;
        let (token, keys) = self.fetch_page_keys(viewer.chapter.id, token).await?;
        let (payload_a, payload_b) = if keys.session_default {
            self.open_chapter(viewer.chapter.id, &token).await?
        } else {
            (None, None)
        };
        let scrambled = if viewer.chapter.scrambled { "1" } else { "0" };
        let base = Self::base()?;
        let mut pages = viewer.chapter.pages;
        pages.sort_by_key(|page| page.position);
        let payload_a = payload_a.unwrap_or_else(|| "null".to_owned());
        let payload_b = payload_b.unwrap_or_else(|| "null".to_owned());
        pages
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let resolved = base.join(&page.url).map_err(|error| {
                    SourceError::Other(format!("invalid page url {}: {error}", page.url))
                })?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!(
                        "{resolved}#{scrambled};{};{};{};{payload_a};{payload_b};{index}",
                        page.mime, keys.chapter_key_b64, keys.grid_size
                    )),
                    music_key: None,
                })
            })
            .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_url_orders_parameters_like_the_original() {
        let empty: &[String] = &[];
        let plain = |page, query, sort, order| ListRequest {
            page,
            query,
            sort,
            order,
            types: empty,
            statuses: empty,
            genres: empty,
        };
        assert_eq!(
            list_url(&plain(1, "", "views", "desc")),
            "https://philiascans.org/api/manga?page=1&perPage=20&orderby=views&order=desc"
        );
        assert_eq!(
            list_url(&plain(2, "love", "", "desc")),
            "https://philiascans.org/api/manga?page=2&perPage=20&q=love&order=desc"
        );
        let types = ["manga".to_owned()];
        assert_eq!(
            list_url(&ListRequest {
                page: 1,
                query: "a b",
                sort: "",
                order: "asc",
                types: &types,
                statuses: empty,
                genres: empty,
            }),
            "https://philiascans.org/api/manga?page=1&perPage=20&q=a%20b&order=asc&types=manga"
        );
    }

    #[test]
    fn filter_positions_pick_states() {
        let change = FilterChange {
            position: 1,
            select_state: Some(3),
            ..FilterChange::default()
        };
        assert_eq!(select_state(&[change], 1), 3);
        assert_eq!(select_state(&[], 1), 0);
    }

    #[test]
    fn reader_errors_map_to_codes() {
        assert!(matches!(
            reader_error(401),
            SourceError::Other(message) if message.contains("Log in")
        ));
        assert!(matches!(reader_error(403), SourceError::Http { code: 403 }));
    }
}
