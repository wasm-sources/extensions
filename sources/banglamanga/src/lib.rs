mod dto;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterPagesDto, MangaDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.banglamanga.com";
const API_BASE_URL: &str = "https://wgeydzfmtehdkosxwnai.supabase.co/rest/v1";
const PAGE_SIZE: i32 = 20;
const SELECT: &str = "id,slug,title_bn,author,artist,status,synopsis_bn,cover_url,genres";
const SELECT_WITH_CHAPTERS: &str = "id,slug,title_bn,author,artist,status,synopsis_bn,cover_url,genres,chapters(id,number,title_bn,publish_at)";

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

pub struct BanglaManga {
    info: SourceInfo,
    net: Net,
}

impl BanglaManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Bangla Manga ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: 2_833_015_868_140_999_166,
                name: "Bangla Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("java.lang.Exception: {error}")))
    }

    async fn fetch_page(&self, page: i32, order: &str) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_SIZE;
        let url = format!(
            "{API_BASE_URL}/mangas?select={}&limit={PAGE_SIZE}&offset={offset}&order={}",
            query_value(SELECT),
            query_value(order)
        );
        let results: Vec<MangaDto> = self.get(&url).await?;
        let has_next_page = results.len() == usize::try_from(PAGE_SIZE).unwrap_or(20);
        Ok(MangasPage {
            mangas: results.into_iter().map(to_smanga).collect(),
            has_next_page,
        })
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

fn query_value(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'*') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn to_smanga(manga: MangaDto) -> SManga {
    let genre = manga
        .genres
        .filter(|g| !g.is_empty())
        .map(|genres| genres.join(", "));
    SManga {
        url: manga.slug,
        title: Some(manga.title_bn),
        thumbnail_url: manga.cover_url,
        author: manga.author,
        artist: manga.artist,
        description: manga.synopsis_bn,
        genre,
        status: status_code(manga.status.as_deref()),
        ..SManga::default()
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed" | "complete") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled" | "canceled") => STATUS_CANCELLED,
        _ => 0,
    }
}

fn parse_date(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text.trim()).map_or(0, |value| value.timestamp_millis())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(value: f64) -> f32 {
    value as f32
}

#[async_trait]
impl Source for BanglaManga {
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
        self.fetch_page(page, "views.desc").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_page(page, "updated_at.desc").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let cleaned: String = query
            .chars()
            .map(|ch| {
                if matches!(ch, ',' | '(' | ')' | '*') {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
        let needle = cleaned.trim();
        if needle.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let filter = format!("(title_bn.ilike.*{needle}*,title_en.ilike.*{needle}*)");
        let url = format!(
            "{API_BASE_URL}/mangas?select={}&or={}",
            query_value(SELECT),
            query_value(&filter)
        );
        let results: Vec<MangaDto> = self.get(&url).await?;
        Ok(MangasPage {
            mangas: results.into_iter().map(to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!(
            "{API_BASE_URL}/mangas?select={}&slug={}",
            query_value(SELECT_WITH_CHAPTERS),
            query_value(&format!("eq.{}", manga.url))
        );
        let results: Vec<MangaDto> = self.get(&url).await?;
        let result = results
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.Exception: Manga not found".to_owned()))?;
        let mut chapters: Vec<SChapter> = result
            .chapters
            .iter()
            .flatten()
            .map(|chapter| SChapter {
                url: chapter.id.clone(),
                name: chapter.title_bn.clone(),
                chapter_number: chapter_number(chapter.number),
                scanlator: None,
                date_upload: parse_date(&chapter.publish_at),
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        let mut details = to_smanga(result);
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/read/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        #[derive(serde::Deserialize)]
        struct ErrorDto {
            error: Option<String>,
        }
        let body = serde_json::json!({ "chapterId": chapter.url }).to_string();
        let make_req = || {
            let mut req = Request::post(
                format!("{BASE_URL}/api/chapter-pages"),
                body.as_bytes().to_vec(),
            );
            req.headers
                .push(("Content-Type".to_owned(), "application/json".to_owned()));
            req.headers.push((
                "Referer".to_owned(),
                format!("{BASE_URL}/read/{}", chapter.url),
            ));
            req
        };
        let mut resp = self.net.send(make_req()).await?;
        if resp.code == 403 {
            let is_adult = serde_json::from_str::<ErrorDto>(&resp.text())
                .ok()
                .and_then(|dto| dto.error)
                .as_deref()
                == Some("adult");
            if !is_adult {
                return Err(SourceError::Http { code: 403 });
            }
            let mut consent = Request::post(
                format!("{BASE_URL}/api/adult-consent"),
                br#"{"adult":true}"#.to_vec(),
            );
            consent
                .headers
                .push(("Content-Type".to_owned(), "application/json".to_owned()));
            consent.headers.push((
                "Referer".to_owned(),
                format!("{BASE_URL}/read/{}", chapter.url),
            ));
            let _ = self.net.send(consent).await?;
            resp = self.net.send(make_req()).await?;
        }
        let resp = resp.success()?;
        let result: ChapterPagesDto = serde_json::from_str(&resp.text())
            .map_err(|err| SourceError::Other(format!("chapter pages json: {err}")))?;
        Ok(result
            .pages
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(idx, page)| Page {
                index: i32::try_from(idx).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url),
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
    fn query_values_encode_like_the_http_client() {
        assert_eq!(
            query_value("id,slug,chapters(id,number)"),
            "id%2Cslug%2Cchapters%28id%2Cnumber%29"
        );
        assert_eq!(query_value("eq./zzzz-missing"), "eq.%2Fzzzz-missing");
        assert_eq!(
            query_value("(title_bn.ilike.*love*,title_en.ilike.*love*)"),
            "%28title_bn.ilike.*love*%2Ctitle_en.ilike.*love*%29"
        );
    }

    #[test]
    fn status_codes_match_the_extension_mapping() {
        assert_eq!(status_code(Some("Ongoing")), STATUS_ONGOING);
        assert_eq!(status_code(Some("complete")), STATUS_COMPLETED);
        assert_eq!(status_code(Some("hiatus")), STATUS_ON_HIATUS);
        assert_eq!(status_code(Some("canceled")), STATUS_CANCELLED);
        assert_eq!(status_code(None), 0);
        assert_eq!(status_code(Some("weird")), 0);
    }

    #[test]
    fn search_strips_query_specials() {
        let cleaned: String = "a,(b)*c"
            .chars()
            .map(|ch| {
                if matches!(ch, ',' | '(' | ')' | '*') {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
        assert_eq!(cleaned.trim(), "a  b  c");
    }

    #[test]
    fn parses_iso_instants() {
        assert_eq!(parse_date("2026-11-23T07:33:53.938Z"), 1_795_419_233_938);
        assert_eq!(parse_date("garbage"), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
