mod dto;
mod flight;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    LatestMangas, MangaDetailsDto, MangaDto, MangasListDto, PagesDto, VolumeChapterDto,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://aniargos.com";
const WARNING: &str = "Credenciais não encontradas. Faça login na web view";
const TOKEN_TTL_MS: i64 = 86_400_000;

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

static TOKENS: LazyLock<Mutex<HashMap<&'static str, Token>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static SEARCH_TOKEN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| token_regex("search"));
static DETAILS_TOKEN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| token_regex("getOne"));
static CHAPTER_TOKEN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| token_regex("getAllChapters"));
static PAGES_TOKEN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| token_regex("getPages"));
static NEXT_CHUNKS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/_next/static/chunks/\w+.js").ok());
static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").ok());

fn token_regex(reference: &str) -> Option<Regex> {
    Regex::new(&format!(
        r#"(?is)=.+createServerReference\)\("([^"]+)"[\s\S]*?"{reference}""#
    ))
    .ok()
}

#[derive(Clone)]
struct Token {
    value: String,
    updated_at: i64,
}

pub struct ArgosComics {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl ArgosComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_731_562_656_488_805_764,
                name: "Argos Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Argos Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let response = self.net.send(request).await?;
        if response.code == 404 {
            if let Ok(mut guard) = TOKENS.lock() {
                guard.clear();
            }
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        Ok(response)
    }

    fn token(&self, kind: &str) -> Option<Token> {
        let guard = TOKENS.lock().ok()?;
        guard
            .get(kind)
            .filter(|token| token.updated_at + TOKEN_TTL_MS >= (self.now)())
            .cloned()
    }

    fn store_token(kind: &'static str, value: String, now: i64) {
        if let Ok(mut guard) = TOKENS.lock() {
            guard.insert(
                kind,
                Token {
                    value,
                    updated_at: now,
                },
            );
        }
    }

    async fn script(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.send(Request::get(url)).await?.success()?.text())
    }

    async fn next_chunks(&self, url: &str) -> Result<Vec<Url>, SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let Ok(script_selector) = Selector::parse("script[src*=chunks]:not([nomodule]):not([id])")
        else {
            return Ok(Vec::new());
        };
        let mut chunks: Vec<String> = doc
            .select(&script_selector)
            .filter_map(|script| abs_url(&base, script, "src"))
            .collect();
        chunks.reverse();
        let lazy: String = doc
            .select(
                &Selector::parse("script")
                    .map_err(|error| SourceError::Other(error.to_string()))?,
            )
            .filter(|script| script.text().collect::<String>().contains("chunks"))
            .map(|script| script.text().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(regex) = NEXT_CHUNKS_RE.as_ref() {
            let mut seen = HashSet::new();
            let mut found: Vec<String> = Vec::new();
            for found_match in regex.find_iter(&lazy) {
                let value = found_match.as_str();
                if seen.insert(value.to_owned()) {
                    found.push(format!("{BASE_URL}{value}"));
                }
            }
            chunks.extend(found);
        }
        let mut seen = HashSet::new();
        Ok(chunks
            .into_iter()
            .filter_map(|chunk| Url::parse(&chunk).ok())
            .filter(|url| seen.insert(url.to_string()))
            .collect())
    }

    async fn require_token(
        &self,
        url: &str,
        kind: &'static str,
        regex: &LazyLock<Option<Regex>>,
    ) -> Result<String, SourceError> {
        if let Some(token) = self.token(kind) {
            return Ok(token.value);
        }
        for chunk in self.next_chunks(url).await? {
            let body = self.script(chunk.as_str()).await?;
            if let Some(value) = match_token(regex, &body) {
                Self::store_token(kind, value.clone(), (self.now)());
                return Ok(value);
            }
        }
        Err(SourceError::Other(WARNING.to_owned()))
    }

    async fn post_action(
        &self,
        url: &str,
        token: &str,
        payload: &str,
    ) -> Result<Response, SourceError> {
        let request = Request::post(url, payload.as_bytes().to_vec())
            .header("Content-Type", "application/json")
            .header("Accept", "*/*")
            .header("Next-Action", token)
            .header("X-Requested-With", "XMLHttpRequest");
        self.send(request).await
    }

    async fn fetch_details(&self, url: &str, payload: &str) -> Result<SManga, SourceError> {
        let token = self
            .require_token(url, "details", &DETAILS_TOKEN_RE)
            .await?;
        let response = self.post_action(url, &token, payload).await?;
        if is_login_url(&response.url) {
            return Err(SourceError::Other("Acesse sua conta".to_owned()));
        }
        let body = response.text();
        extract_rsc::<MangaDetailsDto>(&body, &details_predicate())
            .map(|details| details.to_smanga())
            .ok_or_else(|| SourceError::Other("No manga details in response".to_owned()))
    }

    async fn fetch_chapters(&self, url: &str, payload: &str) -> Result<Vec<SChapter>, SourceError> {
        let token = self
            .require_token(url, "chapters", &CHAPTER_TOKEN_RE)
            .await?;
        let response = self.post_action(url, &token, payload).await?;
        let body = response.text();
        let dto = extract_rsc::<VolumeChapterDto>(&body, &has_keys(&["groups"]))
            .ok_or_else(|| SourceError::Other("No chapters in response".to_owned()))?;
        Ok(dto.to_chapter_list(manga_path(url)))
    }

    async fn get_pages(&self, chapter: &SChapter) -> Result<PagesDto, SourceError> {
        let url = chapter_url(chapter);
        let segments: Vec<String> = Url::parse(&url)
            .ok()
            .and_then(|parsed| {
                parsed
                    .path_segments()
                    .map(|segments| segments.map(str::to_owned).collect())
            })
            .unwrap_or_default();
        let payload = serde_json::to_string(&[
            segments.first().cloned().unwrap_or_default(),
            segments.last().cloned().unwrap_or_default(),
        ])
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let token = self.require_token(&url, "pages", &PAGES_TOKEN_RE).await?;
        let response = self.post_action(&url, &token, &payload).await?;
        if is_login_url(&response.url) {
            return Err(SourceError::Other("Acesse sua conta".to_owned()));
        }
        let body = response.text();
        if extract_rsc::<MangaDetailsDto>(&body, &details_predicate())
            .is_some_and(|details| details.is_upcoming == Some(true))
        {
            return Err(SourceError::Other("Capítulo em desenvolvimento".to_owned()));
        }
        extract_rsc::<PagesDto>(&body, &has_keys(&["pages"]))
            .ok_or_else(|| SourceError::Other("No pages in response".to_owned()))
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

impl MangaDetailsDto {
    fn to_smanga(&self) -> SManga {
        let mut description = self.synopsis.clone();
        if !self.alt_titles.is_empty() {
            description.push_str("\n\nTitulos alternativos: ");
            description.push_str(&self.alt_titles.join(", "));
            description.push('\n');
        }

        SManga {
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.thumbnail.clone()),
            status: details_status(&self.status),
            alt_titles: self.alt_titles.clone(),
            description: Some(description),
            genre: joined_names(&self.genders),
            author: joined_names(&self.authors),
            artist: joined_names(&self.artists),
            ..SManga::default()
        }
    }
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/{}/{}", self.id, self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.thumbnail.clone()),
            status: list_status(&self.status),
            ..SManga::default()
        }
    }
}

impl VolumeChapterDto {
    fn to_chapter_list(&self, path: &str) -> Vec<SChapter> {
        self.volumes
            .iter()
            .flat_map(|volume| volume.chapters.iter())
            .map(|chapter| SChapter {
                url: format!("{path}/capitulo/{}", kotlin_float(chapter.number)),
                name: kotlin_float(chapter.number),
                number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "Only the legacy chapter_number field requires f32"
                )]
                chapter_number: chapter.number as f32,
                date_upload: parse_date(&chapter.created_at),
                ..SChapter::default()
            })
            .collect()
    }
}

fn joined_names(values: &[crate::dto::NamedValue]) -> Option<String> {
    let joined = values
        .iter()
        .map(|value| value.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.trim().is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn kotlin_float(value: f64) -> String {
    format!("{value:?}")
}

fn parse_date(raw: &str) -> i64 {
    let Some(regex) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(raw) else {
        return 0;
    };
    let year = captures.get(1).and_then(|m| m.as_str().parse().ok());
    let month = captures.get(2).and_then(|m| m.as_str().parse().ok());
    let day = captures.get(3).and_then(|m| m.as_str().parse().ok());
    let (Some(year), Some(month), Some(day)) = (year, month, day) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|time| Utc.from_local_datetime(&time).single())
        .map_or(0, |value| value.timestamp_millis())
}

fn list_status(status: &str) -> i32 {
    match status.to_lowercase().as_str() {
        "active" | "up_to_date" => STATUS_ONGOING,
        "hiatus" => STATUS_ON_HIATUS,
        "finished" => STATUS_COMPLETED,
        _ => 0,
    }
}

fn details_status(status: &str) -> i32 {
    match status.to_lowercase().as_str() {
        "active" | "up_to_date" => STATUS_ONGOING,
        "coming_soon" => 8,
        "hiatus" => STATUS_ON_HIATUS,
        "finished" => STATUS_COMPLETED,
        _ => 0,
    }
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn manga_path(url: &str) -> &str {
    url.strip_prefix(BASE_URL).unwrap_or(url)
}

fn is_login_url(url: &str) -> bool {
    Url::parse(url).is_ok_and(|parsed| parsed.path() == "/login")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map(|url| url.to_string())
}

fn match_token(regex: &LazyLock<Option<Regex>>, body: &str) -> Option<String> {
    regex
        .as_ref()?
        .captures(body)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
}

fn has_keys(keys: &'static [&'static str]) -> impl Fn(&Value) -> bool {
    move |value: &Value| {
        value
            .as_object()
            .is_some_and(|object| keys.iter().all(|key| object.get(*key).is_some()))
    }
}

fn details_predicate() -> impl Fn(&Value) -> bool {
    has_keys(&["title", "cover_image", "synopsis"])
}

fn extract_rsc<T: DeserializeOwned>(body: &str, predicate: &dyn Fn(&Value) -> bool) -> Option<T> {
    let payloads = flight::extract_stream(body);
    let found = payloads.find(predicate)?;
    serde_json::from_value(found).ok()
}

#[async_trait]
impl Source for ArgosComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/projetos?page={page}");
        let response = self
            .send(
                Request::get(url)
                    .header("rsc", "1")
                    .header("Accept", "text/x-component")
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?;
        let body = response.text();
        let dto = extract_rsc::<MangasListDto>(&body, &has_keys(&["projects", "pagination"]))
            .ok_or_else(|| SourceError::Other("No mangas in response".to_owned()))?;
        Ok(MangasPage {
            mangas: dto.projects.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: dto.pagination.has_next_page,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .send(
                Request::get(format!("{BASE_URL}/"))
                    .header("rsc", "1")
                    .header("Accept", "text/x-component")
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?;
        let body = response.text();
        let dto = extract_rsc::<LatestMangas>(&body, &has_keys(&["lastUpdates"]))
            .ok_or_else(|| SourceError::Other("No mangas in response".to_owned()))?;
        Ok(MangasPage {
            mangas: dto.last_updates.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let token = self
            .require_token(&format!("{BASE_URL}/"), "search", &SEARCH_TOKEN_RE)
            .await?;
        let payload = serde_json::to_string(&[query])
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .post_action(&format!("{BASE_URL}/"), &token, &payload)
            .await?;
        let body = response.text();
        let mangas = extract_rsc::<Vec<MangaDto>>(&body, &is_manga_array)
            .unwrap_or_default()
            .iter()
            .map(MangaDto::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = manga_url(&manga);
        let payload = serde_json::to_string(&path_segments(&url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let chapter_list = if fetch_chapters {
            self.fetch_chapters(&url, &payload).await
        } else {
            Ok(chapters)
        };
        let details = if fetch_details {
            self.fetch_details(&url, &payload).await
        } else {
            Ok(manga)
        };
        let mut updated = details?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let dto = self.get_pages(chapter).await?;
        Ok(dto
            .pages
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.src.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn path_segments(url: &str) -> Vec<String> {
    Url::parse(url)
        .ok()
        .and_then(|parsed| {
            parsed
                .path_segments()
                .map(|segments| segments.map(str::to_owned).collect())
        })
        .unwrap_or_default()
}

fn is_manga_array(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items
            .first()
            .is_some_and(|item| item.get("id").is_some() && item.get("link").is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_token_regexes_and_matches_actions() {
        let pattern = token_regex("getOne").expect("regex");
        let body = r#"H=(0,z.createServerReference)("605933d255a2b84b597a01decff280aa98cc84c44a",z.callServer,void 0,z.findSourceMapURL,"getOne"),H=(0,z.createServerRefer"#;
        let token = pattern
            .captures(body)
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str().to_owned());
        assert_eq!(
            token.as_deref(),
            Some("605933d255a2b84b597a01decff280aa98cc84c44a")
        );
    }

    #[test]
    fn reads_manga_paths_and_statuses() {
        let dto = MangaDetailsDto {
            title: "Title".to_owned(),
            alt_titles: vec!["A".to_owned(), "B".to_owned()],
            thumbnail: "https://img".to_owned(),
            status: "coming_soon".to_owned(),
            synopsis: "Plot".to_owned(),
            genders: vec![crate::dto::NamedValue {
                name: "Action".to_owned(),
            }],
            artists: Vec::new(),
            authors: Vec::new(),
            is_upcoming: None,
        };
        let manga = dto.to_smanga();
        assert_eq!(
            manga.description.as_deref(),
            Some("Plot\n\nTitulos alternativos: A, B\n")
        );
        assert_eq!(manga.alt_titles, ["A", "B"]);
        assert_eq!(manga.status, 8);
        assert_eq!(manga.genre.as_deref(), Some("Action"));
        assert_eq!(list_status("UP_TO_DATE"), STATUS_ONGOING);
        assert_eq!(list_status("Hiatus"), STATUS_ON_HIATUS);
    }

    #[test]
    fn formats_chapter_numbers_like_kotlin() {
        assert_eq!(kotlin_float(1.0), "1.0");
        assert_eq!(kotlin_float(12.5), "12.5");
        assert_eq!(parse_date("2024-02-19"), 1_708_300_800_000);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
