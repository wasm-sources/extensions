#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Number, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://doujiva.com";
const API_URL: &str = "https://doujiva.com/api/v1";
const SOURCE_ID: i64 = 1_868_981_745_168_096_185;
const PAGE_LIMIT: i32 = 24;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaListResponse {
    #[serde(default)]
    data: Vec<MangaDto>,
    meta: Option<Meta>,
    #[serde(default)]
    ok: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDetailResponse {
    data: Option<MangaDto>,
    #[serde(default)]
    ok: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    #[serde(default)]
    total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDto {
    slug: String,
    title: String,
    description: Option<String>,
    cover_url: Option<String>,
    language: Option<String>,
    media_type: Option<String>,
    #[serde(default)]
    page_count: i32,
    status: Option<String>,
    #[serde(default)]
    tags: Vec<TagDto>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
    source_name: Option<String>,
}

#[derive(Deserialize)]
struct TagDto {
    name: String,
    category: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: String,
    number: f64,
    title: Option<String>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct ChapterPagesResponse {
    #[serde(default)]
    data: Vec<ChapterPageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterPageDto {
    image_url: String,
}

pub struct Doujiva {
    info: SourceInfo,
    net: Net,
}

fn tag_names(tags: &[TagDto], categories: &[&str]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for tag in tags {
        if categories.contains(&tag.category.as_str()) {
            let trimmed = tag.name.trim();
            if !trimmed.is_empty() && seen.insert(trimmed) {
                out.push(trimmed.to_owned());
            }
        }
    }
    out
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|s| !s.trim().is_empty())
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_ascii_uppercase).as_deref() {
        Some("COMPLETED") => 2,
        Some("ONGOING") => 1,
        Some("HIATUS" | "ON_HIATUS") => 6,
        _ => 0,
    }
}

fn build_description(dto: &MangaDto) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(desc) = non_blank(dto.description.as_deref()) {
        parts.push(desc.to_owned());
    }
    if dto.page_count > 0 {
        parts.push(format!("Pages: {}", dto.page_count));
    }
    if let Some(lang) = non_blank(dto.language.as_deref()) {
        parts.push(format!("Language: {lang}"));
    }
    if let Some(media_type) = non_blank(dto.media_type.as_deref()) {
        parts.push(format!("Type: {media_type}"));
    }
    if let Some(source_name) = non_blank(dto.source_name.as_deref()) {
        parts.push(format!("Source: {source_name}"));
    }
    let joined = parts.join("\n");
    (!joined.trim().is_empty()).then_some(joined)
}

fn to_smanga(dto: &MangaDto) -> Option<SManga> {
    if dto.slug.trim().is_empty() || dto.title.trim().is_empty() {
        return None;
    }
    let mut memo = Map::new();
    let genres = tag_names(&dto.tags, &["TAG", "PARODY"]);
    let authors = tag_names(&dto.tags, &["ARTIST", "GROUP"]);
    memo.insert("slug".to_owned(), Value::String(dto.slug.clone()));
    Some(SManga {
        url: dto.slug.clone(),
        title: Some(dto.title.clone()),
        thumbnail_url: non_blank(dto.cover_url.as_deref()).map(str::to_owned),
        description: build_description(dto),
        language: dto.language.clone().filter(|s| !s.trim().is_empty()),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        author: (!authors.is_empty()).then(|| authors.join(", ")),
        status: parse_status(dto.status.as_deref()),
        memo,
        ..SManga::default()
    })
}

fn to_schapter_list(dto: &MangaDto) -> Vec<SChapter> {
    dto.chapters
        .iter()
        .map(|chapter| {
            let mut memo = Map::new();
            memo.insert("slug".to_owned(), Value::String(dto.slug.clone()));
            if let Some(num) = Number::from_f64(chapter.number) {
                memo.insert("number".to_owned(), Value::Number(num));
            }
            let num_str = chapter.number.to_string();
            let num_clean = num_str.strip_suffix(".0").unwrap_or(&num_str);
            let mut name = format!("Chapter {num_clean}");
            if let Some(title) = non_blank(chapter.title.as_deref()) {
                name.push_str(" - ");
                name.push_str(title);
            }
            let date_upload = chapter
                .created_at
                .as_deref()
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map_or(0, |dt| dt.timestamp_millis());
            SChapter {
                url: chapter.id.clone(),
                name,
                number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
                chapter_number: chapter.number.to_string().parse().unwrap_or(-1.0),
                scanlator: None,
                date_upload,
                memo,
                ..Default::default()
            }
        })
        .collect()
}

fn slug_from_url(url: &Url) -> Option<String> {
    let segments: Vec<&str> = url
        .path_segments()?
        .filter(|seg| !seg.trim().is_empty())
        .collect();
    if segments.len() >= 2 && *segments.first()? == "manga" {
        Some((*segments.get(1)?).to_owned())
    } else {
        None
    }
}

impl Doujiva {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Doujiva".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Doujiva ({})", lang.to_uppercase()),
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

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json from {url}: {error}")))
    }

    async fn manga_list(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/manga"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("sort", sort)
            .append_pair("page", &page.to_string())
            .append_pair("limit", &PAGE_LIMIT.to_string());
        let response: MangaListResponse = self.get_json(url.as_str()).await?;
        if !response.ok || response.data.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let total_pages = response.meta.map_or(1, |m| m.total_pages);
        Ok(MangasPage {
            mangas: response.data.iter().filter_map(to_smanga).collect(),
            has_next_page: page < total_pages,
        })
    }

    async fn fetch_manga_dto(&self, slug: &str) -> Result<Option<MangaDto>, SourceError> {
        let url = format!("{API_URL}/manga/{slug}");
        let response: MangaDetailResponse = self.get_json(&url).await?;
        if !response.ok {
            return Ok(None);
        }
        Ok(response.data)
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
impl Source for Doujiva {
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
        self.manga_list(page, "popular-today").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, "newest").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if let Ok(parsed) = Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(slug) = slug_from_url(&parsed)
            && let Some(dto) = self.fetch_manga_dto(&slug).await?
            && let Some(mut manga) = to_smanga(&dto)
        {
            manga.initialized = true;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        if trimmed.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let mut url = Url::parse(&format!("{API_URL}/search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("q", trimmed)
            .append_pair("page", &page.to_string())
            .append_pair("limit", &PAGE_LIMIT.to_string());
        let response: MangaListResponse = self.get_json(url.as_str()).await?;
        if !response.ok || response.data.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let total_pages = response.meta.map_or(1, |m| m.total_pages);
        Ok(MangasPage {
            mangas: response.data.iter().filter_map(to_smanga).collect(),
            has_next_page: page < total_pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let slug = manga.url.clone();
        let dto = self
            .fetch_manga_dto(&slug)
            .await?
            .ok_or_else(|| SourceError::Other(format!("Doujiva manga not found: {slug}")))?;
        let details = if fetch_details {
            to_smanga(&dto).map_or(manga, |mut parsed| {
                parsed.url = slug;
                parsed.initialized = true;
                parsed
            })
        } else {
            manga
        };
        let chapter_list = if fetch_chapters {
            to_schapter_list(&dto)
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = &chapter.url;
        let slug = chapter
            .memo
            .get("slug")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                SourceError::Other(format!(
                    "Missing Doujiva manga slug for chapter: {chapter_id}"
                ))
            })?;
        let url = format!("{API_URL}/manga/{slug}/chapters/{chapter_id}");
        let response: ChapterPagesResponse = self.get_json(&url).await?;
        Ok(response
            .data
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url),
                music_key: None,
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
