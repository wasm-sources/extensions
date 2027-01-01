use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://eshadow.net";
const SOURCE_ID: i64 = 8_617_573_161_604_126_293;
const NPE: &str = "java.lang.NullPointerException: null";
const UNRESERVED: &str = "-._~";

pub struct Eshadow {
    info: SourceInfo,
    net: Net,
}

impl Eshadow {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "EShadow".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("EShadow ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn mangas(&self, page: i32, query: Option<&str>) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/api/manga?page={page}");
        if let Some(query) = query {
            url.push_str("&query=");
            url.push_str(&encode(query));
        }
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let list: MangaList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(list.to_mangas_page())
    }

    async fn fetch_image(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[derive(Deserialize)]
struct MangaList {
    data: Vec<Manga>,
    limit: i32,
    page: i32,
    total: i32,
}

impl MangaList {
    fn to_mangas_page(&self) -> MangasPage {
        MangasPage {
            mangas: self.data.iter().map(Manga::to_smanga).collect(),
            has_next_page: self.page.saturating_mul(self.limit) < self.total,
        }
    }
}

#[derive(Deserialize)]
struct Manga {
    id: String,
    slug: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

impl Manga {
    fn to_smanga(&self) -> SManga {
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::from(self.slug.clone()));
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone(),
            description: self.description.clone(),
            status: status_code(self.status.as_deref()),
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    number: i32,
    #[serde(default)]
    images: Vec<String>,
    #[serde(default)]
    published_at: Option<String>,
}

impl Chapter {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    fn to_schapter(&self) -> Result<SChapter, SourceError> {
        let id = self
            .id
            .clone()
            .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
        let name = match &self.title {
            Some(title) => format!("الفصل {} - {title}", self.number),
            None => format!("الفصل {}", self.number),
        };
        let mut memo = Map::new();
        memo.insert(
            "pages".to_owned(),
            Value::Array(self.images.iter().cloned().map(Value::from).collect()),
        );
        Ok(SChapter {
            url: id,
            name,
            chapter_number: self.number as f32,
            date_upload: self.published_at.as_deref().map_or(0, parse_date),
            memo,
            scanlator: None,
            ..Default::default()
        })
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ONGOING") => 1,
        Some("COMPLETED") => 2,
        Some("HIATUS") => 6,
        _ => 0,
    }
}

fn parse_date(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || UNRESERVED.contains(character) {
            out.push(character);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn memo_string(memo: &Map<String, Value>, key: &str) -> Result<String, SourceError> {
    memo.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(NPE.to_owned()))
}

#[async_trait]
impl Source for Eshadow {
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
        self.mangas(page, None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.mangas(page, Some(query)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/api/manga/{}", manga.url))
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let dto: Manga = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut chapters = dto
            .chapters
            .iter()
            .map(Chapter::to_schapter)
            .collect::<Result<Vec<_>, _>>()?;
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        let mut updated = dto.to_smanga();
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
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
                memo_string(&manga.memo, "slug")?
            )),
            None => None,
        };
        Ok((
            manga_url,
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/read/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let images = chapter
            .memo
            .get("pages")
            .ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
        let images: Vec<String> = serde_json::from_value(images.clone())
            .map_err(|error| SourceError::Other(error.to_string()))?;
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
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_image(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_image(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_tachiyomi_codes() {
        assert_eq!(status_code(Some("ONGOING")), 1);
        assert_eq!(status_code(Some("COMPLETED")), 2);
        assert_eq!(status_code(Some("HIATUS")), 6);
        assert_eq!(status_code(Some("OTHER")), 0);
        assert_eq!(status_code(None), 0);
    }

    #[test]
    fn chapter_names_carry_the_optional_title() {
        let chapter = Chapter {
            id: Some("abc".to_owned()),
            title: Some("البداية".to_owned()),
            number: 12,
            images: vec!["https://a/1.jpg".to_owned()],
            published_at: Some("2026-12-06T13:19:17.000Z".to_owned()),
        };
        let chapter = chapter.to_schapter().expect("chapter");
        assert_eq!(chapter.name, "الفصل 12 - البداية");
        assert_eq!(chapter.chapter_number.to_bits(), 12.0_f32.to_bits());
        assert_eq!(
            chapter.memo.get("pages"),
            Some(&serde_json::json!(["https://a/1.jpg"]))
        );
        assert_ne!(chapter.date_upload, 0);
    }

    #[test]
    fn chapters_without_an_id_fail() {
        let chapter = Chapter {
            id: None,
            title: None,
            number: 1,
            images: Vec::new(),
            published_at: None,
        };
        assert!(chapter.to_schapter().is_err());
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode("love"), "love");
        assert_eq!(encode("مانجا"), "%D9%85%D8%A7%D9%86%D8%AC%D8%A7");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
