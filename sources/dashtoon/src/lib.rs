#[cfg(target_arch = "wasm32")]
mod wasm;

mod nextjs;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::{Mutex, mpsc::Sender};
use url::{Position, Url, form_urlencoded};

const BASE: &str = "https://dashtoon.com";
const REFERER: &str = "https://dashtoon.com/";
const API: &str = "https://api.dashtoon.ai/api/v2/reader";
const FIREBASE_KEY: &str = "AIzaSyB_2aDH3U9GS2J9CDahwqGPSZkTF59mzNc";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Show {
    #[serde(rename = "id")]
    _id: String,
    name: String,
    creator: Option<String>,
    description: Option<String>,
    genre: Option<String>,
    trope: Option<String>,
    #[serde(default)]
    metadata: Vec<Metadata>,
}

#[derive(Deserialize)]
struct Metadata {
    r#type: String,
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeEntry {
    episode: Episode,
    lock_data: Option<LockData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    id: String,
    name: String,
    sequence: f32,
    release_date: Option<i64>,
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockData {
    #[serde(default)]
    is_locked: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Panel {
    image_url: String,
    sequence: i32,
}

#[derive(Deserialize)]
struct FirebaseSession {
    #[serde(alias = "idToken")]
    id_token: String,
    #[serde(alias = "refreshToken")]
    refresh_token: String,
    #[serde(alias = "expiresIn")]
    expires_in: String,
}

#[derive(Default)]
struct Session {
    token: Option<FirebaseSession>,
    expiry: i64,
}

pub struct Dashtoon {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    session: Mutex<Session>,
    hide_locked: AtomicBool,
}

impl Dashtoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 5_660_868_393_218_262_003,
                name: "Dashtoon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("Dashtoon ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
            now,
            session: Mutex::default(),
            hide_locked: AtomicBool::new(false),
        }
    }

    async fn document(&self, path: &str) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE}{path}"))
                    .header("Referer", REFERER)
                    .header(
                        "Accept",
                        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                    ),
            )
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let url = Url::parse(&response.url).map_err(|err| SourceError::Other(err.to_string()))?;
        let base = doc
            .select(&parse_selector("base[href]")?)
            .find_map(|el| resolved_url(&url, el, "href"))
            .unwrap_or(url);
        Ok((doc, base))
    }

    async fn catalogue(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.document("/comics").await?;
        let links = parse_selector(r#"a[href^="/comics/read/"]"#)?;
        let images = parse_selector("img")?;
        Ok(doc
            .select(&links)
            .filter_map(|link| link.select(&images).next().map(|img| (link, img)))
            .map(|(link, img)| {
                let url = resolved_url(&base, link, "href")
                    .map_or_else(String::new, |url| url[Position::BeforePath..].to_owned());
                let src = resolved_url(&base, img, "src").map_or_else(String::new, Into::into);
                let mut manga = blank_manga(url, img.attr("alt").unwrap_or_default().to_owned());
                manga.thumbnail_url = Some(without_resizing(&src).to_owned());
                manga
            })
            .collect())
    }

    async fn details(&self, path: &str) -> Result<SManga, SourceError> {
        let (doc, base) = self.document(path).await?;
        let value = nextjs::extract_nextjs_html(&doc, &|value| {
            value.get("creator").is_some() && value.get("genre").is_some()
        })?
        .ok_or_else(|| SourceError::Other("Missing show data".to_owned()))?;
        let show: Show = serde_json::from_value(value).map_err(|error| json_error(&error))?;
        let url = doc
            .select(&parse_selector("link[rel=canonical]")?)
            .next()
            .map_or_else(
                || path.to_owned(),
                |el| {
                    resolved_url(&base, el, "href")
                        .map_or_else(String::new, |url| url[Position::BeforePath..].to_owned())
                },
            );
        let genre = {
            let mut seen = HashSet::new();
            [show.genre.as_deref(), show.trope.as_deref()]
                .into_iter()
                .flatten()
                .flat_map(|item| item.split(','))
                .map(str::trim)
                .filter(|item| !item.is_empty() && seen.insert(*item))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut manga = blank_manga(url, show.name);
        manga.author = show.creator.filter(|name| !name.trim().is_empty());
        manga.description = show.description.as_deref().and_then(markdown_description);
        manga.genre = (!genre.is_empty()).then_some(genre);
        manga.thumbnail_url = show
            .metadata
            .into_iter()
            .find(|entry| entry.r#type == "BANNER_THUMBNAIL_V2")
            .and_then(|entry| entry.value);
        manga.initialized = true;
        Ok(manga)
    }

    async fn token(&self, renew: bool) -> Result<String, SourceError> {
        let mut session = self.session.lock().await;
        if !renew
            && (self.now)() < session.expiry
            && let Some(token) = &session.token
        {
            return Ok(token.id_token.clone());
        }
        let mut updated = None;
        if let Some(token) = &session.token {
            let body = form_urlencoded::Serializer::new(String::new())
                .append_pair("grant_type", "refresh_token")
                .append_pair("refresh_token", &token.refresh_token)
                .finish();
            let response = self
                .net
                .send(
                    xhr(Request::post(
                        format!("https://securetoken.googleapis.com/v1/token?key={FIREBASE_KEY}"),
                        body.into_bytes(),
                    ))
                    .header("Content-Type", "application/x-www-form-urlencoded"),
                )
                .await?;
            if (200..300).contains(&response.code) {
                updated = Some(
                    serde_json::from_slice::<FirebaseSession>(&response.body)
                        .map_err(|error| json_error(&error))?,
                );
            }
        }
        let updated = if let Some(token) = updated {
            token
        } else {
            let url = format!(
                "https://identitytoolkit.googleapis.com/v1/accounts:signUp?key={FIREBASE_KEY}"
            );
            let request = xhr(Request::post(
                url,
                br#"{"returnSecureToken":true}"#.to_vec(),
            ))
            .header("Content-Type", "application/json; charset=utf-8");
            let response = self.net.send(request).await?.success()?;
            serde_json::from_slice::<FirebaseSession>(&response.body)
                .map_err(|error| json_error(&error))?
        };
        let expiry_seconds = updated
            .expires_in
            .parse::<i64>()
            .map_err(|err| SourceError::Other(err.to_string()))?;
        let id = updated.id_token.clone();
        session.expiry =
            (self.now)().wrapping_add(expiry_seconds.wrapping_sub(300).wrapping_mul(1000));
        session.token = Some(updated);
        drop(session);
        Ok(id)
    }

    async fn api(&self, path: &str) -> Result<Response, SourceError> {
        let request = |token: String| {
            xhr(Request::get(format!("{API}/{path}")))
                .header("Authorization", format!("Bearer {token}"))
        };
        let response = self.net.send(request(self.token(false).await?)).await?;
        if response.code == 401 {
            return self
                .net
                .send(request(self.token(true).await?))
                .await?
                .success();
        }
        response.success()
    }

    async fn episodes(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let hide_locked = self.hide_locked.load(Ordering::Relaxed);
        let response = self.api(&format!("episode/show/{id}")).await?;
        let entries: Vec<EpisodeEntry> =
            serde_json::from_slice(&response.body).map_err(|error| json_error(&error))?;
        let mut chapters = Vec::new();
        for entry in entries {
            let episode = entry.episode;
            let locked = entry.lock_data.is_some_and(|lock| lock.is_locked);
            if episode
                .state
                .as_deref()
                .is_some_and(|state| state != "PUBLISHED")
                || (hide_locked && locked)
            {
                continue;
            }
            let mut memo = Map::new();
            let name = if locked {
                memo.insert("locked".to_owned(), Value::Bool(true));
                format!("🔒 {}", episode.name)
            } else {
                episode.name
            };
            chapters.push(SChapter {
                url: format!("/comics/read/{id}/episodes/{}", episode.id),
                name,
                date_upload: episode.release_date.unwrap_or_default(),
                chapter_number: episode.sequence,
                scanlator: None,
                memo,
                ..Default::default()
            });
        }
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        Ok(chapters)
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", REFERER))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Dashtoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("pref_hide_locked".to_owned()),
            title: Some("Hide locked episodes".to_owned()),
            summary: Some(
                "Locked episodes (🔒) can only be unlocked in the Dashtoon app.".to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked.load(Ordering::Relaxed)),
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
        {
            self.hide_locked.store(value, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.catalogue().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mangas = if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            match deeplink_path(&url) {
                Some(path) => vec![self.details(&path).await?],
                None => Vec::new(),
            }
        } else {
            let query = query.trim().to_lowercase();
            self.catalogue()
                .await?
                .into_iter()
                .filter(|manga| {
                    manga
                        .title
                        .as_deref()
                        .is_some_and(|title| title.to_lowercase().contains(&query))
                })
                .collect()
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()));
        }
        let details = async {
            if fetch_details {
                self.details(&manga.url).await.map(Some)
            } else {
                Ok(None)
            }
        };
        let episodes = async {
            if fetch_chapters {
                self.episodes(show_id(&manga.url)).await
            } else {
                Ok(chapters)
            }
        };
        let (details, chapters) = tokio::try_join!(details, episodes)?;
        if let Some(mut details) = details {
            details.url = manga.url;
            details.thumbnail_url = manga.thumbnail_url.or(details.thumbnail_url);
            manga = details;
        }
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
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
            manga.map(|manga| format!("{BASE}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter
            .memo
            .get("locked")
            .and_then(|v| v.as_bool().or_else(|| v.as_str()?.parse().ok()))
            == Some(true)
        {
            return Ok(Vec::new());
        }
        let id = chapter.url.rsplit('/').next().unwrap_or_default();
        let response = self.api(&format!("panel/episode/{id}")).await?;
        let mut panels: Vec<Panel> =
            serde_json::from_slice(&response.body).map_err(|error| json_error(&error))?;
        panels.sort_by_key(|panel| panel.sequence);
        Ok(panels
            .into_iter()
            .enumerate()
            .map(|(index, panel)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(panel.image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        let result = self.fetch(url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(result)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

fn parse_selector(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|err| SourceError::Other(err.to_string()))
}

fn resolved_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<Url> {
    let value = element.attr(attr)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok()
}

fn without_resizing(url: &str) -> &str {
    url.split_once("/cdn-cgi/image/").map_or(url, |(_, tail)| {
        tail.split_once('/').map_or(tail, |(_, original)| original)
    })
}

fn show_id(path: &str) -> &str {
    let tail = path.rsplit('_').next().unwrap_or(path);
    tail.rsplit('/').next().unwrap_or(tail)
}

fn deeplink_path(url: &Url) -> Option<String> {
    if url.host_str()? != "dashtoon.com" {
        return None;
    }
    let mut segments = url.path_segments()?;
    if segments.next()? != "comics" || segments.next()? != "read" {
        return None;
    }
    let show = segments.next()?;
    show.rsplit('_')
        .next()?
        .starts_with("SHO")
        .then(|| format!("/comics/read/{show}"))
}

fn xhr(request: Request) -> Request {
    request
        .header("Referer", REFERER)
        .header("Origin", BASE)
        .header("Accept", "*/*")
}

fn json_error(error: &serde_json::Error) -> SourceError {
    SourceError::Other(error.to_string())
}

fn blank_manga(url: String, title: String) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn markdown_description(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut backticks = text.bytes().filter(|&byte| byte == b'`').count();
    let mut output = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index != 0 {
            output.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let marker = markdown_marker(line);
        for (index, ch) in line.char_indices() {
            if ch == '`' {
                backticks -= 1;
            }
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<')
                || (ch == '`' && backticks > 0)
                || marker == Some(index)
            {
                output.push('\\');
            }
            output.push(ch);
        }
    }
    Some(output)
}

fn markdown_marker(line: &str) -> Option<usize> {
    let space_or_end = |tail: &str| tail.chars().next().is_none_or(char::is_whitespace);
    let hashes = line.bytes().take_while(|&ch| ch == b'#').count();
    if line.starts_with('>')
        || line.starts_with("~~~")
        || line.strip_prefix(['-', '+']).is_some_and(space_or_end)
        || ((1..=6).contains(&hashes) && space_or_end(&line[hashes..]))
        || (line.starts_with(['-', '=', ':', '|', '~'])
            && line.bytes().all(|ch| b"-=:|~ \t".contains(&ch)))
    {
        return Some(0);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    ((1..=9).contains(&digits)
        && line[digits..]
            .strip_prefix(['.', ')'])
            .is_some_and(space_or_end))
    .then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_show_paths_and_ids() {
        let url =
            Url::parse("https://dashtoon.com/comics/read/title_SHO1/episodes/EP2?x=y").unwrap();
        assert_eq!(
            deeplink_path(&url).as_deref(),
            Some("/comics/read/title_SHO1")
        );
        assert_eq!(show_id("/comics/read/a_b_SHO1"), "SHO1");
        assert_eq!(show_id("/comics/read/missing"), "missing");
        assert_eq!(
            without_resizing(
                "https://site.invalid/cdn-cgi/image/width=200/https://img.invalid/a.png"
            ),
            "https://img.invalid/a.png"
        );
    }

    #[test]
    fn escapes_plain_description() {
        assert_eq!(
            markdown_description("  Heading\n - *item*\n 2. \x60code\x60 ").as_deref(),
            Some("Heading\n\\- \\*item\\*\n2\\. \\\x60code\x60")
        );
        assert_eq!(markdown_description("   "), None);
    }
}
