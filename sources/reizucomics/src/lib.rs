#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://reizucomics.com";
const API_URL: &str = "https://zrydzcqveheuwviyerto.supabase.co/rest/v1";
const CDN_URL: &str = "https://cdn.reizucomics.com";
const SUPABASE_HOST: &str = "zrydzcqveheuwviyerto.supabase.co";
const SOURCE_ID: i64 = 1_524_441_003_627_325_028;
const NAME: &str = "Reizu Comics";
const ANON_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InpyeWR6Y3F2ZWhldXd2aXllcnRvIiwicm9sZSI6ImFub24iLCJpYXQiOjE3NjM3ODEzOTUsImV4cCI6MjA3OTM1NzM5NX0.9YWTbyCsK5itpTMFnNT8q6nOYfpIRc7Aslm8OQHe7QU";
const COMIC_SELECT: &str = "id,slug,title,description,cover_image_url,cover_r2_key,genres,status,work_type,has_adult_content";
const PAGE_SIZE: i32 = 20;

static HOST_PATH_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9.-]+\.[a-z]{2,}(/|$)").ok());

#[derive(Deserialize)]
struct ComicRow {
    id: String,
    slug: Option<String>,
    title: Option<String>,
    description: Option<String>,
    cover_image_url: Option<String>,
    cover_r2_key: Option<String>,
    genres: Option<Vec<String>>,
    status: Option<String>,
    work_type: Option<String>,
}

impl ComicRow {
    fn to_smanga(&self) -> SManga {
        let thumbnail = resolve_media_url(self.cover_image_url.as_deref());
        let thumbnail = if thumbnail.is_empty() {
            resolve_media_url(self.cover_r2_key.as_deref())
        } else {
            thumbnail
        };
        SManga {
            url: self.id.clone(),
            title: Some(
                self.title
                    .clone()
                    .filter(|title| !title.is_empty())
                    .or_else(|| self.slug.clone())
                    .unwrap_or_else(|| "Sin título".to_owned()),
            ),
            thumbnail_url: Some(thumbnail).filter(|url| !url.is_empty()),
            description: self.description.clone(),
            genre: self.genres.as_ref().map(|genres| genres.join(", ")),
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct RankingRow {
    comic_id: String,
    slug: Option<String>,
    title: Option<String>,
    cover_image_url: Option<String>,
    cover_r2_key: Option<String>,
    genres: Option<Vec<String>>,
    work_type: Option<String>,
}

impl RankingRow {
    fn to_smanga(&self) -> SManga {
        let thumbnail = resolve_media_url(self.cover_image_url.as_deref());
        let thumbnail = if thumbnail.is_empty() {
            resolve_media_url(self.cover_r2_key.as_deref())
        } else {
            thumbnail
        };
        SManga {
            url: self.comic_id.clone(),
            title: Some(
                self.title
                    .clone()
                    .filter(|title| !title.is_empty())
                    .or_else(|| self.slug.clone())
                    .unwrap_or_else(|| "Sin título".to_owned()),
            ),
            thumbnail_url: Some(thumbnail).filter(|url| !url.is_empty()),
            genre: self.genres.as_ref().map(|genres| genres.join(", ")),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct RecentRow {
    id: String,
    slug: Option<String>,
    title: Option<String>,
    cover_image_url: Option<String>,
    cover_r2_key: Option<String>,
    genres: Option<Vec<String>>,
    status: Option<String>,
    work_type: Option<String>,
    total_count: Option<i32>,
}

impl RecentRow {
    fn to_smanga(&self) -> SManga {
        let thumbnail = resolve_media_url(self.cover_image_url.as_deref());
        let thumbnail = if thumbnail.is_empty() {
            resolve_media_url(self.cover_r2_key.as_deref())
        } else {
            thumbnail
        };
        SManga {
            url: self.id.clone(),
            title: Some(
                self.title
                    .clone()
                    .filter(|title| !title.is_empty())
                    .or_else(|| self.slug.clone())
                    .unwrap_or_else(|| "Sin título".to_owned()),
            ),
            thumbnail_url: Some(thumbnail).filter(|url| !url.is_empty()),
            genre: self.genres.as_ref().map(|genres| genres.join(", ")),
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterRow {
    id: String,
    chapter_number: Option<f64>,
    title: Option<String>,
    is_locked: Option<bool>,
    is_special: Option<bool>,
    published_at: Option<String>,
    comics: Option<ComicRow>,
}

impl ChapterRow {
    fn to_schapter(&self, comic_id: &str) -> SChapter {
        let number = format_chapter_number(self.chapter_number);
        let mut name = String::new();
        if self.is_special == Some(true) {
            name.push_str("Especial ");
        }
        name.push_str("Capítulo ");
        name.push_str(&number);
        if let Some(title) = self.title.as_ref().filter(|title| !title.is_empty()) {
            name.push_str(": ");
            name.push_str(title);
        }
        if self.is_locked == Some(true) {
            name.push_str(" 🔒");
        }
        SChapter {
            url: format!("{comic_id}/{}", self.id),
            name,
            chapter_number: self.chapter_number.map_or(0.0, chapter_number_f32),
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map_or(0, |date| date.timestamp_millis()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterPages {
    content_url: Option<Value>,
    content_r2_keys: Option<Vec<String>>,
    content_r2_keys_paged: Option<Vec<String>>,
    content_r2_keys_scroll: Option<Vec<String>>,
    is_locked: Option<bool>,
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("completed") => 2,
        Some("paused" | "hiatus") => 6,
        Some("ongoing") => 1,
        Some("cancelled") => 5,
        _ => 0,
    }
}

fn chapter_number_f32(value: f64) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let number = value as f32;
    number
}

fn format_chapter_number(number: Option<f64>) -> String {
    let Some(number) = number else {
        return "0".to_owned();
    };
    if number.fract() == 0.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "whole chapter numbers fit in i64"
        )]
        let whole = number as i64;
        whole.to_string()
    } else {
        format!("{number}")
    }
}

fn host_path(value: &str) -> bool {
    HOST_PATH_RE
        .as_ref()
        .is_some_and(|regex| regex.is_match(value))
}

fn resolve_media_url(raw: Option<&str>) -> String {
    let key = raw.unwrap_or("").trim();
    if key.is_empty() {
        return String::new();
    }
    let normalized = if key.starts_with("http://") || key.starts_with("https://") {
        key.to_owned()
    } else if let Some(rest) = key.strip_prefix("//") {
        format!("https://{rest}")
    } else if host_path(key) {
        format!("https://{key}")
    } else {
        key.to_owned()
    };
    if normalized.starts_with(CDN_URL)
        || normalized.contains(".r2.dev")
        || normalized.contains("pub-")
    {
        return normalized;
    }
    if normalized.contains("cdn.doki-labs.net") {
        return normalized.replace("cdn.doki-labs.net", "cdn.reizucomics.com");
    }
    if normalized.contains("doki-labs.net") {
        return normalized.replace("doki-labs.net", "reizucomics.com");
    }
    if normalized.contains("cdn.reizucomics.com") || normalized.contains("reizucomics.com") {
        return normalized;
    }
    if normalized.contains(SUPABASE_HOST)
        && (normalized.contains("/storage/v1/object/public/")
            || normalized.contains("/storage/v1/object/sign/"))
    {
        let path = normalized
            .split_once("/storage/v1/object/public/")
            .map_or(normalized.as_str(), |(_, rest)| rest);
        let path = path
            .split_once("/storage/v1/object/sign/")
            .map_or(path, |(_, rest)| rest);
        let path = path.split('?').next().unwrap_or("");
        if !path.is_empty() && path != normalized {
            return format!("{CDN_URL}/{path}");
        }
        return normalized;
    }
    if let Some(path) = key.strip_prefix("supabase:") {
        let path = path.trim_start_matches('/');
        return if path.is_empty() {
            String::new()
        } else {
            format!("{CDN_URL}/{path}")
        };
    }
    if normalized.starts_with("http://") || normalized.starts_with("https://") {
        return normalized;
    }
    format!("{CDN_URL}/{}", key.trim_start_matches('/'))
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

fn content_urls(value: &Value) -> Vec<String> {
    match value {
        Value::Object(map) => {
            let scroll = string_list(map.get("scroll"));
            if scroll.is_empty() {
                let mut paginated = string_list(map.get("paginated"));
                if !paginated.is_empty() {
                    paginated.remove(0);
                }
                paginated
            } else {
                scroll
            }
        }
        Value::Array(_) => string_list(Some(value)),
        Value::String(text) => {
            if text.starts_with('{') || text.starts_with('[') {
                serde_json::from_str::<Value>(text)
                    .map_or_else(|_| Vec::new(), |parsed| content_urls(&parsed))
            } else if text.is_empty() {
                Vec::new()
            } else {
                vec![text.clone()]
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => Vec::new(),
    }
}

fn clean_keys(keys: Option<&Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in keys.into_iter().flatten() {
        let url = resolve_media_url(Some(key));
        if !url.is_empty() && out.last() != Some(&url) {
            out.push(url);
        }
    }
    out
}

fn resolve_page_urls(row: &ChapterPages) -> Vec<String> {
    let paged = clean_keys(row.content_r2_keys_paged.as_ref());
    let scroll = clean_keys(row.content_r2_keys_scroll.as_ref());
    if !paged.is_empty() || !scroll.is_empty() {
        return if paged.is_empty() { scroll } else { paged };
    }
    let legacy = clean_keys(row.content_r2_keys.as_ref());
    if !legacy.is_empty() {
        return legacy;
    }
    let mut out: Vec<String> = Vec::new();
    for url in row
        .content_url
        .as_ref()
        .map_or_else(Vec::new, content_urls)
        .into_iter()
        .map(|key| resolve_media_url(Some(&key)))
        .filter(|url| !url.is_empty())
    {
        if out.last() != Some(&url) {
            out.push(url);
        }
    }
    out
}

fn api_headers(request: Request) -> Request {
    request
        .header("apikey", ANON_KEY)
        .header("Authorization", format!("Bearer {ANON_KEY}"))
}

fn json<T: serde::de::DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_str(&response.text()).map_err(|error| SourceError::Other(error.to_string()))
}

fn api_base() -> Result<Url, SourceError> {
    Url::parse(API_URL).map_err(|error| SourceError::Other(format!("invalid url: {error}")))
}

pub struct ReizuComics {
    info: SourceInfo,
    net: Net,
}

impl ReizuComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn rpc<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        body: String,
    ) -> Result<T, SourceError> {
        let request = api_headers(
            Request::post(format!("{API_URL}/rpc/{method}"), body.into_bytes())
                .header("Content-Type", "application/json"),
        );
        let response = self.net.send(request).await?.success()?;
        json(&response)
    }

    async fn get_comics<T: serde::de::DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let response = self
            .net
            .send(api_headers(Request::get(url.to_string())))
            .await?
            .success()?;
        json(&response)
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
impl Source for ReizuComics {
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
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let limit = PAGE_SIZE * page;
        let body = format!(
            "{{\"p_days\":null,\"p_genre\":\"all\",\"p_work_type\":\"all\",\"p_reading_format\":\"all\",\"p_language\":\"es\",\"p_limit\":{limit}}}"
        );
        let rows: Vec<RankingRow> = self.rpc("get_comics_by_period_views", body).await?;
        let rows: Vec<RankingRow> = rows
            .into_iter()
            .filter(|row| row.work_type.as_deref() != Some("novel"))
            .collect();
        let total = rows.len();
        let offset = usize::try_from((page - 1) * PAGE_SIZE).unwrap_or_default();
        let entries = rows
            .into_iter()
            .skip(offset)
            .take(usize::try_from(PAGE_SIZE).unwrap_or_default())
            .map(|row| row.to_smanga())
            .collect();
        Ok(MangasPage {
            mangas: entries,
            has_next_page: total >= usize::try_from(limit).unwrap_or_default(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_SIZE;
        let body = format!(
            "{{\"p_locale\":\"es\",\"p_search\":null,\"p_letter\":null,\"p_statuses\":null,\"p_work_type\":null,\"p_orientation\":null,\"p_format\":null,\"p_periodicity\":null,\"p_genres\":null,\"p_show_exclusive\":false,\"p_show_adult\":false,\"p_show_reizu_og\":false,\"p_show_roty\":false,\"p_month\":null,\"p_offset\":{offset},\"p_limit\":{PAGE_SIZE}}}"
        );
        let rows: Vec<RecentRow> = self.rpc("get_comics_by_recent_chapter", body).await?;
        let total = rows.first().and_then(|row| row.total_count).unwrap_or(0);
        let rows: Vec<RecentRow> = rows
            .into_iter()
            .filter(|row| row.work_type.as_deref() != Some("novel"))
            .collect();
        let size = i32::try_from(rows.len()).unwrap_or(i32::MAX);
        Ok(MangasPage {
            mangas: rows.iter().map(RecentRow::to_smanga).collect(),
            has_next_page: offset + size < total,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let mut url = api_base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot append path".to_owned()))?
            .push("comics");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("select", COMIC_SELECT);
            pairs.append_pair("approval_status", "eq.approved");
            pairs.append_pair("language", "eq.es");
            pairs.append_pair("status", "neq.draft");
            pairs.append_pair("status", "neq.pending_review");
            pairs.append_pair("status", "neq.cancelled");
            pairs.append_pair("title", &format!("ilike.*{query}*"));
            pairs.append_pair("order", "title.asc");
            pairs.append_pair("limit", &PAGE_SIZE.to_string());
            pairs.append_pair("offset", &((page - 1) * PAGE_SIZE).to_string());
        }
        let rows: Vec<ComicRow> = self.get_comics(url).await?;
        let rows: Vec<ComicRow> = rows
            .into_iter()
            .filter(|row| row.work_type.as_deref() != Some("novel"))
            .collect();
        Ok(MangasPage {
            mangas: rows.iter().map(ComicRow::to_smanga).collect(),
            has_next_page: rows.len() >= usize::try_from(PAGE_SIZE).unwrap_or_default(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut url = api_base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot append path".to_owned()))?
            .push("chapters");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair(
                "select",
                &format!("id,chapter_number,title,is_locked,is_special,published_at,comics({COMIC_SELECT})"),
            );
            pairs.append_pair("comic_id", &format!("eq.{}", manga.url));
            pairs.append_pair("is_published", "eq.true");
            pairs.append_pair("order", "chapter_number.desc");
        }
        let rows: Vec<ChapterRow> = self.get_comics(url).await?;
        let mut details = rows
            .first()
            .and_then(|row| row.comics.as_ref())
            .map_or_else(|| manga.clone(), ComicRow::to_smanga);
        details.initialized = true;
        let (mut regulars, specials): (Vec<&ChapterRow>, Vec<&ChapterRow>) =
            rows.iter().partition(|row| row.is_special != Some(true));
        regulars.extend(specials);
        let chapters = regulars
            .into_iter()
            .map(|row| row.to_schapter(&manga.url))
            .collect();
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
        let chapter_id = chapter
            .url
            .split_once('/')
            .map_or(chapter.url.as_str(), |(_, id)| id);
        let mut url = api_base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot append path".to_owned()))?
            .push("chapters");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair(
                "select",
                "content_url,content_r2_keys,content_r2_keys_paged,content_r2_keys_scroll,is_locked",
            );
            pairs.append_pair("is_published", "eq.true");
            pairs.append_pair("limit", "1");
            pairs.append_pair("id", &format!("eq.{chapter_id}"));
        }
        let rows: Vec<ChapterPages> = self.get_comics(url).await?;
        let row = rows
            .first()
            .ok_or_else(|| SourceError::Other("Capítulo no encontrado".to_owned()))?;
        if row.is_locked == Some(true) {
            return Err(SourceError::Other(
                "Este capítulo está bloqueado en Reizu Comics (requiere RP)".to_owned(),
            ));
        }
        let images = resolve_page_urls(row);
        if images.is_empty() {
            return Err(SourceError::Other(
                "No se encontraron páginas para este capítulo".to_owned(),
            ));
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
    fn media_urls_go_through_the_cdn() {
        assert_eq!(
            resolve_media_url(Some("/uploads/obras/a.webp")),
            "https://cdn.reizucomics.com/uploads/obras/a.webp"
        );
        assert_eq!(
            resolve_media_url(Some("cdn.reizucomics.com/chapters/1.webp")),
            "https://cdn.reizucomics.com/chapters/1.webp"
        );
        assert_eq!(
            resolve_media_url(Some(
                "https://zrydzcqveheuwviyerto.supabase.co/storage/v1/object/public/works/a.webp?v=1"
            )),
            "https://cdn.reizucomics.com/works/a.webp"
        );
        assert_eq!(
            resolve_media_url(Some("supabase:works/b.webp")),
            "https://cdn.reizucomics.com/works/b.webp"
        );
        assert_eq!(resolve_media_url(None), "");
    }

    #[test]
    fn stringified_content_urls_are_expanded() {
        let value = Value::String(
            r#"["cdn.reizucomics.com/a.webp","cdn.reizucomics.com/b.webp"]"#.to_owned(),
        );
        assert_eq!(
            content_urls(&value),
            vec![
                "cdn.reizucomics.com/a.webp".to_owned(),
                "cdn.reizucomics.com/b.webp".to_owned()
            ]
        );
        let object =
            serde_json::json!({"scroll": ["a.webp", "b.webp"], "paginated": ["cover.webp"]});
        assert_eq!(content_urls(&object), vec!["a.webp", "b.webp"]);
        let paginated = serde_json::json!({"paginated": ["cover.webp", "a.webp"]});
        assert_eq!(content_urls(&paginated), vec!["a.webp"]);
    }

    #[test]
    fn chapter_numbers_print_without_a_trailing_zero() {
        assert_eq!(format_chapter_number(Some(47.0)), "47");
        assert_eq!(format_chapter_number(Some(47.5)), "47.5");
        assert_eq!(format_chapter_number(None), "0");
    }
}
