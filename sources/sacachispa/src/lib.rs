#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sacachispa.site";
const API_URL: &str = "https://api.sacachispa.site/api";
const CDN_URL: &str = "https://cdn.sacachispa.site/";
const SOURCE_ID: i64 = 388_932_303_664_463_452;
const HIDE_LOCKED_PREF: &str = "hide_patreon_chapters";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PAGE_SIZE: i32 = 24;
const MAX_PAGE_SIZE: i32 = 100;
const CHAPTER_PAGE_SIZE: i32 = 500;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 3;
const STATUS_DROPPED: i32 = 7;
const STATUS_UNKNOWN: i32 = 0;

static UUID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").ok()
});

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
struct MangaListResponse {
    data: Vec<MangaListDto>,
    pagination: PaginationDto,
}

#[derive(Deserialize)]
struct MangaListDto {
    id: String,
    slug: String,
    title: String,
    cover: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    status: Option<String>,
    demographic: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
}

#[derive(Deserialize)]
struct MangaDetailDto {
    id: String,
    slug: String,
    title: String,
    status: String,
    authors: Vec<NamedDto>,
    artists: Vec<NamedDto>,
    genres: Vec<NamedDto>,
    cover: Option<String>,
    #[serde(default)]
    synopses: Vec<SynopsisDto>,
    #[serde(default)]
    titles: Vec<AltTitleDto>,
    demographic: Option<String>,
}

#[derive(Deserialize)]
struct NamedDto {
    name: String,
}

#[derive(Deserialize)]
struct AltTitleDto {
    title: String,
}

#[derive(Deserialize)]
struct SynopsisDto {
    synopsis: String,
}

#[derive(Deserialize)]
struct ReleaseListResponse {
    data: Vec<ReleaseDto>,
    pagination: PaginationDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseDto {
    id: String,
    chapter: ChapterRefDto,
    published_at: String,
    manga: MangaListDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterRefDto {
    chapter: String,
    title: Option<String>,
    patreon_only: bool,
    free_at: Option<String>,
}

#[derive(Deserialize)]
struct PageListDto {
    items: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    url: String,
}

#[derive(Deserialize)]
struct ErrorResponse {
    error: ErrorDto,
}

#[derive(Deserialize)]
struct ErrorDto {
    message: String,
}

#[derive(Deserialize)]
struct PaginationDto {
    page: i32,
    pages: i32,
}

pub struct Sacachispa {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

impl Sacachispa {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "SACACHISPA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("SACACHISPA ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(true),
        }
    }

    fn hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide Patreon-exclusive chapters".to_owned()),
            summary: Some("Chapters will be hidden".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked()),
            default: true,
        }]
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(json_request(url)).await?.success()?;
        parse_json(&response.text())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_details(&self, manga: &SManga) -> Result<MangaDetailDto, SourceError> {
        let response = self
            .net
            .send(json_request(&format!("{API_URL}/manga/{}", manga.url)))
            .await?
            .success()?;
        let data: Data<MangaDetailDto> = parse_json(&response.text())?;
        Ok(data.data)
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let manga_id = if is_uuid(&manga.url) {
            manga.url.clone()
        } else if let Some(id) = manga.memo.get("id").and_then(Value::as_str) {
            id.to_owned()
        } else {
            self.manga_details(manga).await?.id
        };
        let hide_locked = self.hide_locked();
        let now = (self.now)();
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let url = format!(
                "{API_URL}/releases?mangaId={manga_id}&page={page}&limit={CHAPTER_PAGE_SIZE}"
            );
            let response: ReleaseListResponse = self.get_json(&url).await?;
            for release in response.data {
                if let Some(chapter) = release.to_schapter(hide_locked, now) {
                    chapters.push(chapter);
                }
            }
            page += 1;
            if page > response.pagination.pages {
                break;
            }
        }
        chapters.sort_by(|left, right| {
            right
                .chapter_number
                .partial_cmp(&left.chapter_number)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(chapters)
    }
}

impl ReleaseDto {
    fn to_schapter(&self, hide_locked: bool, now: i64) -> Option<SChapter> {
        let free_time = self.chapter.free_at.as_deref().map_or(0, parse_instant);
        let is_locked = if free_time > 0 {
            free_time > now
        } else {
            self.chapter.patreon_only
        };
        if hide_locked && is_locked {
            return None;
        }
        let mut name = String::new();
        if is_locked {
            name.push_str("🔒 ");
        }
        name.push_str("Chapter ");
        name.push_str(&self.chapter.chapter);
        if let Some(title) = self.chapter.title.as_deref()
            && !title.trim().is_empty()
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        Some(SChapter {
            url: self.id.clone(),
            name,
            number: self
                .chapter
                .chapter
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(ext_common::metadata::chapter_number_string),
            content_access: if is_locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: self.chapter.chapter.parse::<f32>().unwrap_or(-1.0),
            date_upload: parse_instant(&self.published_at),
            ..SChapter::default()
        })
    }
}

fn is_uuid(value: &str) -> bool {
    UUID_RE.as_ref().is_some_and(|re| re.is_match(value))
}

fn json_request(url: &str) -> Request {
    Request::get(url).header("Accept", "application/json")
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(format!("parse json: {error}")))
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |instant| instant.timestamp_millis())
}

fn cover_url(cover: Option<&str>) -> Option<String> {
    let cover = cover?;
    Url::parse(CDN_URL)
        .ok()?
        .join(cover)
        .map(|url| url.to_string())
        .ok()
}

fn status_of(status: Option<&str>) -> i32 {
    match status {
        Some("ONGOING") => STATUS_ONGOING,
        Some("COMPLETED") => STATUS_COMPLETED,
        Some("HIATUS") => STATUS_ON_HIATUS,
        Some("DROPPED") => STATUS_DROPPED,
        _ => STATUS_UNKNOWN,
    }
}

fn genre_list(demographic: Option<&str>, genres: &[String]) -> Option<String> {
    let mut all: Vec<String> = demographic
        .filter(|value| *value != "NONE")
        .map(str::to_owned)
        .into_iter()
        .collect();
    all.extend(genres.iter().cloned());
    let joined = all.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

impl MangaListDto {
    fn to_manga(&self) -> SManga {
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(self.slug.clone()));
        let author = self.authors.join(", ");
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: cover_url(self.cover.as_deref()),
            author: if author.is_empty() {
                None
            } else {
                Some(author)
            },
            genre: genre_list(self.demographic.as_deref(), &self.genres),
            status: status_of(self.status.as_deref()),
            memo,
            ..SManga::default()
        }
    }
}

impl MangaDetailDto {
    fn to_manga(&self, stored_url: &str) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id.clone()));
        memo.insert("slug".to_owned(), Value::String(self.slug.clone()));
        let author = self
            .authors
            .iter()
            .map(|author| author.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let artist = self
            .artists
            .iter()
            .map(|artist| artist.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let genre_names: Vec<String> = self.genres.iter().map(|genre| genre.name.clone()).collect();
        let mut parts: Vec<String> = Vec::new();
        if let Some(synopsis) = self.synopses.first() {
            parts.push(synopsis.synopsis.clone());
        }
        let mut alt_titles: Vec<String> = Vec::new();
        for alt in &self.titles {
            if alt.title != self.title && !alt_titles.contains(&alt.title) {
                alt_titles.push(alt.title.clone());
            }
        }
        if !alt_titles.is_empty() {
            let list = alt_titles
                .iter()
                .map(|title| format!("- {title}"))
                .collect::<Vec<_>>()
                .join("\n");
            parts.push(format!("**Alternative titles:**\n{list}"));
        }
        let description = parts.join("\n\n");
        SManga {
            url: stored_url.to_owned(),
            title: Some(self.title.clone()),
            thumbnail_url: cover_url(self.cover.as_deref()),
            author: if author.is_empty() {
                None
            } else {
                Some(author)
            },
            artist: if artist.is_empty() {
                None
            } else {
                Some(artist)
            },
            genre: genre_list(self.demographic.as_deref(), &genre_names),
            alt_titles: self.titles.iter().map(|t| t.title.clone()).collect(),
            description: if description.is_empty() {
                None
            } else {
                Some(description)
            },
            status: status_of(Some(self.status.as_str())),
            memo,
            ..SManga::default()
        }
    }
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
    let commissions = select_state(changes, 1) == 1;
    let page_size = PAGE_SIZE;
    let mut url = Url::parse(&format!("{API_URL}/manga"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        if !query.trim().is_empty() {
            pairs.append_pair("q", query);
        } else if commissions {
            pairs.append_pair("is_commission", "true");
        }
        pairs.append_pair("page", &page.to_string());
        pairs.append_pair("limit", &page_size.to_string());
    }
    let mut path = url.path().to_owned();
    if !query.trim().is_empty() {
        path.push_str("/search");
        url.set_path(&path);
    }
    Ok(url.to_string())
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Catalog applies without a text search".to_owned(),
        },
        Filter::Select {
            name: "Catalog".to_owned(),
            values: vec!["Series".to_owned(), "Commissions".to_owned()],
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[async_trait]
impl Source for Sacachispa {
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
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = enabled;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/releases?page={page}&limit={MAX_PAGE_SIZE}");
        let response: ReleaseListResponse = self.get_json(&url).await?;
        let mut mangas: Vec<SManga> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for release in response.data {
            let manga = release.manga.to_manga();
            if seen.contains(&manga.url) {
                continue;
            }
            seen.push(manga.url.clone());
            mangas.push(manga);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(page, query, filters)?;
        let response: MangaListResponse = self.get_json(&url).await?;
        let mangas = response.data.iter().map(MangaListDto::to_manga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: response.pagination.page < response.pagination.pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let detail = self.manga_details(&manga).await?;
            let mut parsed = detail.to_manga(&manga.url);
            parsed.initialized = true;
            Some(parsed)
        } else {
            None
        };
        let fetched = if fetch_chapters {
            Some(self.chapter_list(&manga).await?)
        } else {
            None
        };
        Ok(MangaUpdate {
            manga: details.unwrap_or(manga),
            chapters: fetched.unwrap_or(chapters),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            let slug = manga
                .memo
                .get("slug")
                .and_then(Value::as_str)
                .unwrap_or(&manga.url);
            format!("{BASE_URL}/manga/{}/{slug}", manga.url)
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/read/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{API_URL}/releases/{}/pages", chapter.url);
        let response = self.net.send(json_request(&url)).await?;
        if response.code == 403
            && response
                .header("Content-Type")
                .is_some_and(|value| value.starts_with("application/json"))
        {
            let error: ErrorResponse = parse_json(&response.text())?;
            return Err(SourceError::Other(error.error.message));
        }
        if !response.is_success() {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let data: Data<PageListDto> = parse_json(&response.text())?;
        Ok(data
            .data
            .items
            .into_iter()
            .enumerate()
            .map(|(index, item)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(item.url),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_urls_resolve_against_the_cdn() {
        assert_eq!(
            cover_url(Some("mangas/covers/abc.webp")).as_deref(),
            Some("https://cdn.sacachispa.site/mangas/covers/abc.webp")
        );
        assert_eq!(cover_url(None), None);
    }

    #[test]
    fn genres_put_the_demographic_first() {
        assert_eq!(
            genre_list(Some("SEINEN"), &["EROTICA".to_owned()]).as_deref(),
            Some("SEINEN, EROTICA")
        );
        assert_eq!(genre_list(Some("NONE"), &[]), None);
        assert_eq!(genre_list(None, &[]), None);
    }

    #[test]
    fn statuses_map_to_the_tachiyomi_codes() {
        assert_eq!(status_of(Some("ONGOING")), 1);
        assert_eq!(status_of(Some("COMPLETED")), 2);
        assert_eq!(status_of(Some("HIATUS")), 3);
        assert_eq!(status_of(Some("DROPPED")), 7);
        assert_eq!(status_of(Some("OTHER")), 0);
        assert_eq!(status_of(None), 0);
    }

    #[test]
    fn instants_parse_iso_timestamps() {
        assert_eq!(parse_instant("2026-11-17T08:54:35.194Z"), 1_794_905_675_194);
        assert_eq!(parse_instant("nope"), 0);
    }

    #[test]
    fn chapter_names_add_the_lock_marker_and_title() {
        let release = ReleaseDto {
            id: "id".to_owned(),
            chapter: ChapterRefDto {
                chapter: "2".to_owned(),
                title: Some("The start".to_owned()),
                patreon_only: true,
                free_at: None,
            },
            published_at: "2026-11-17T08:54:35.194Z".to_owned(),
            manga: MangaListDto {
                id: "m".to_owned(),
                slug: "slug".to_owned(),
                title: "Title".to_owned(),
                cover: None,
                authors: Vec::new(),
                status: None,
                demographic: None,
                genres: Vec::new(),
            },
        };
        let visible = release.to_schapter(false, 0).unwrap();
        assert_eq!(visible.name, "🔒 Chapter 2 - The start");
        assert_eq!(visible.chapter_number, 2.0);
        assert!(release.to_schapter(true, 0).is_none());
        let free = ReleaseDto {
            chapter: ChapterRefDto {
                chapter: "3".to_owned(),
                title: None,
                patreon_only: true,
                free_at: Some("2026-11-17T00:00:00Z".to_owned()),
            },
            ..release
        };
        assert!(free.to_schapter(true, 0).is_none());
        assert!(free.to_schapter(true, 1_800_000_000_000).is_some());
    }

    #[test]
    fn search_urls_follow_the_catalog_and_query() {
        assert_eq!(
            search_url(1, "love", &[]).unwrap(),
            "https://api.sacachispa.site/api/manga/search?q=love&page=1&limit=24"
        );
        assert_eq!(
            search_url(2, "", &[]).unwrap(),
            "https://api.sacachispa.site/api/manga?page=2&limit=24"
        );
        let commissions = [FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_url(1, "", &commissions).unwrap(),
            "https://api.sacachispa.site/api/manga?is_commission=true&page=1&limit=24"
        );
    }

    #[test]
    fn uuids_are_recognized() {
        assert!(is_uuid("d70cf04c-e030-4626-b835-fffcc061682f"));
        assert!(!is_uuid("/zzzz-missing"));
    }

    #[test]
    fn responses_parse_into_the_expected_shapes() {
        let release: ReleaseListResponse = parse_json(
            r#"{"data":[{"id":"a","chapter":{"chapter":"1","title":null,"patreonOnly":false,"freeAt":null},"publishedAt":"2026-11-17T08:53:17.008Z","manga":{"id":"m","slug":"s","title":"T","cover":null,"authors":[],"status":null,"demographic":null,"genres":[]}}],"pagination":{"page":1,"pages":1}}"#,
        )
        .unwrap();
        assert_eq!(release.data.first().unwrap().chapter.chapter, "1");
        assert_eq!(release.pagination.pages, 1);
    }
}
