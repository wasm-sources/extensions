mod date;
mod dto;
mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use tokio::sync::mpsc::Sender;

use crate::dto::{
    Branch, BranchesResponse, ChaptersResponse, PageEntry, PagesResponse, SearchResponse,
    TitleDetailResponse,
};
use crate::dto::{GENRES, STATUS_LABELS, TAGS, TYPE_LABELS};
use crate::parse::{to_schapter, to_smanga, to_smanga_details};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://astramanga.org";
const SOURCE_ID: i64 = 7_938_304_578_940_592_570;
const PAGE_SIZE: i32 = 30;
const CHAPTERS_PAGE_SIZE: i32 = 5000;

pub struct AstraManga {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl AstraManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "AstraManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AstraManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn api_url() -> &'static str {
        "https://api.astramanga.org/api/v1"
    }

    fn media_url() -> String {
        format!("{BASE_URL}/media")
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        let response: Response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        Ok(response.text())
    }

    fn catalog_url(sort: &str, page: i32) -> String {
        let params = [
            ("sort", sort.to_owned()),
            ("page", page.to_string()),
            ("page_size", PAGE_SIZE.to_string()),
        ];
        format!(
            "https://api.astramanga.org/api/v1/search?{}",
            encode_params(&params)
        )
    }

    fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
        let mut params: Vec<(&str, String)> = Vec::new();
        params.push(("sort", filters::sort_key(changes)));
        let genres = filters::tri_states(changes, 1, GENRES);
        for value in &genres.included {
            params.push(("genres", value.clone()));
        }
        for value in &genres.excluded {
            params.push(("exclude_genres", value.clone()));
        }
        let tags = filters::tri_states(changes, 2, TAGS);
        for value in &tags.included {
            params.push(("tags", value.clone()));
        }
        for value in &tags.excluded {
            params.push(("exclude_tags", value.clone()));
        }
        if let Some(value) = filters::select_id(changes, 3, TYPE_LABELS) {
            params.push(("type", value));
        }
        if let Some(value) = filters::select_id(changes, 4, STATUS_LABELS) {
            params.push(("status", value));
        }
        if !query.trim().is_empty() {
            params.push(("query", query.trim().to_owned()));
        }
        params.push(("page", page.to_string()));
        params.push(("page_size", PAGE_SIZE.to_string()));
        format!(
            "https://api.astramanga.org/api/v1/search?{}",
            encode_params(&params)
        )
    }

    async fn catalog(&self, url: String) -> Result<MangasPage, SourceError> {
        let body = self.get_text(url).await?;
        let response: SearchResponse = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("invalid search response: {error}")))?;
        let media = Self::media_url();
        Ok(MangasPage {
            mangas: response
                .data
                .titles
                .iter()
                .map(|title| to_smanga(title, &media))
                .collect(),
            has_next_page: response.data.current_page < response.data.total_pages,
        })
    }

    async fn fetch_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let body = self
            .get_text(format!("{}/titles/{slug}", Self::api_url()))
            .await?;
        let response: TitleDetailResponse = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("invalid details: {error}")))?;
        Ok(to_smanga_details(&response.data, &Self::media_url()))
    }

    async fn fetch_branches(&self, title_id: &str) -> Result<Vec<Branch>, SourceError> {
        let body = self
            .get_text(format!("{}/titles/{title_id}/branches", Self::api_url()))
            .await?;
        let response: BranchesResponse = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("invalid branches: {error}")))?;
        Ok(response.data.branches)
    }

    async fn fetch_chapters(
        &self,
        title_id: &str,
        slug: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let branches = self.fetch_branches(title_id).await?;
        let mut chapters = Vec::new();
        for branch in &branches {
            let page_size = branch
                .count_chapters
                .filter(|count| *count > 0)
                .unwrap_or(0);
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "chapter counts are far below f64 precision limits"
            )]
            let total_pages = ((page_size as f64) / f64::from(CHAPTERS_PAGE_SIZE)).ceil();
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "chapter counts are far below i32::MAX"
            )]
            let total_pages = (total_pages as i32).max(1);
            for page in 1..=total_pages {
                let body = self
                    .get_text(format!(
                        "{}/branches/{}/chapters?page={page}&page_size={CHAPTERS_PAGE_SIZE}",
                        Self::api_url(),
                        branch.id
                    ))
                    .await?;
                let response: ChaptersResponse = serde_json::from_str(&body)
                    .map_err(|error| SourceError::Other(format!("invalid chapters: {error}")))?;
                chapters.extend(
                    response
                        .data
                        .items
                        .iter()
                        .map(|chapter| to_schapter(chapter, slug, branch.name.as_deref())),
                );
            }
        }
        let number = |chapter: &SChapter| {
            chapter
                .number
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(f64::NEG_INFINITY)
        };
        chapters.sort_by(|left, right| {
            number(right)
                .total_cmp(&number(left))
                .then_with(|| right.date_upload.cmp(&left.date_upload))
        });
        Ok(chapters)
    }

    async fn fetch_pages(&self, chapter: &SChapter) -> Result<Vec<PageEntry>, SourceError> {
        let id = chapter.url.rsplit('/').next().unwrap_or_default();
        let body = self
            .get_text(format!("{}/chapters/{id}/pages", Self::api_url()))
            .await?;
        let response: PagesResponse = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("invalid pages: {error}")))?;
        Ok(response.data.pages)
    }
}

fn encode_params(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode_component(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn memo_id(manga: &SManga) -> Option<String> {
    let value = manga.memo.get("id")?;
    let text = match value {
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

fn split_chapter_url(url: &str) -> Result<(&str, &str, &str), SourceError> {
    let mut parts = url.splitn(3, '/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(slug), Some(number), Some(id)) => Ok((slug, number, id)),
        _ => Err(SourceError::Other(format!(
            "Invalid chapter URL format: {url}"
        ))),
    }
}

#[async_trait]
impl Source for AstraManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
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
        self.catalog(Self::catalog_url("-popularity", page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(Self::catalog_url("-updated_at", page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.catalog(Self::search_url(page, query, changes)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let updated = if fetch_details {
            let mut updated = self.fetch_details(&slug).await?;
            updated.initialized = true;
            updated
        } else if memo_id(&manga).is_none() {
            let fetched = self.fetch_details(&slug).await?;
            let mut updated = manga;
            updated.memo = fetched.memo;
            updated
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let title_id = memo_id(&updated)
                .ok_or_else(|| SourceError::Other("missing title id in manga memo".to_owned()))?;
            self.fetch_chapters(&title_id, &slug).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let (slug, number, id) = split_chapter_url(&chapter.url)?;
                Ok(Some(format!(
                    "{BASE_URL}/manga/{slug}/read/{number}?chapterId={id}"
                )))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let entries = self.fetch_pages(chapter).await?;
        Ok(entries
            .iter()
            .enumerate()
            .map(|(index, entry)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(entry.image_url.clone()),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn builds_catalog_urls_with_the_original_parameter_order() {
        assert_eq!(
            AstraManga::catalog_url("-popularity", 2),
            "https://api.astramanga.org/api/v1/search?sort=-popularity&page=2&page_size=30"
        );
    }

    #[test]
    fn reads_the_title_id_from_the_memo() {
        let mut manga = SManga::default();
        manga.memo.insert("id".to_owned(), serde_json::json!(3804));
        assert_eq!(memo_id(&manga).as_deref(), Some("3804"));
        manga.memo.clear();
        assert_eq!(memo_id(&manga), None);
    }

    #[test]
    fn splits_chapter_urls() {
        assert_eq!(
            split_chapter_url("slug/176/746244").ok(),
            Some(("slug", "176", "746244"))
        );
        assert!(split_chapter_url("slug").is_err());
    }
}
