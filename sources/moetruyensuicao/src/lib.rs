mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{ApiResponse, ChapterListData, ChapterReaderData, ListApiResponse, MangaItem};
use crate::filters::SearchFilters;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://moe.suicaodex.com";
const SOURCE_ID: i64 = 7_257_946_851_767_599_928;
const PAGE_SIZE: i32 = 20;

pub struct MoeTruyenSuiCao {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl MoeTruyenSuiCao {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MoeTruyenSuiCao (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MoeTruyenSuiCao (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid response: {error}")))
    }

    fn catalog_url(page: i32, extra: &[(&str, String)]) -> String {
        let mut params = vec![("page", page.to_string()), ("limit", PAGE_SIZE.to_string())];
        params.extend(extra.iter().cloned());
        format!("{BASE_URL}/v2/manga?{}", encode_params(&params))
    }

    fn popular_url(page: i32) -> String {
        let params = [
            ("page", page.to_string()),
            ("limit", PAGE_SIZE.to_string()),
            ("sort_by", "views".to_owned()),
            ("time", "all_time".to_owned()),
        ];
        format!("{BASE_URL}/v2/manga/top?{}", encode_params(&params))
    }

    fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
        let state: SearchFilters = filters::search_filters(changes).map_err(SourceError::Other)?;
        let mut extra: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            extra.push(("q", query.to_owned()));
        }
        if !state.genres.is_empty() {
            extra.push(("genre", state.genres.join(",")));
        }
        if !state.excluded_genres.is_empty() {
            extra.push(("genrex", state.excluded_genres.join(",")));
        }
        if let Some(status) = state.status {
            extra.push(("status", status));
        }
        extra.push(("sort", state.sort));
        Ok(Self::catalog_url(page, &extra))
    }

    async fn catalog(&self, url: String) -> Result<MangasPage, SourceError> {
        let page = page_of(&url);
        let response: ListApiResponse<MangaItem> = self.get_json(url).await?;
        let has_next_page = response
            .meta
            .and_then(|meta| meta.pagination)
            .is_some_and(|pagination| page < pagination.total_pages);
        Ok(MangasPage {
            mangas: response.data.iter().map(to_smanga).collect(),
            has_next_page,
        })
    }
}

fn page_of(url: &str) -> i32 {
    url.split(['?', '&'])
        .find_map(|part| part.strip_prefix("page="))
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(1)
}

fn to_smanga(item: &MangaItem) -> SManga {
    SManga {
        url: item.id.to_string(),
        title: Some(item.title.clone()),
        thumbnail_url: item.cover_url.clone().or_else(|| item.cover.clone()),
        author: item.author.clone(),
        description: item.description.clone(),
        genre: item.genres.as_ref().map(|genres| {
            genres
                .iter()
                .map(|genre| genre.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }),
        status: status_of(item.status.as_deref()),
        ..SManga::default()
    }
}

fn status_of(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("cancelled") => 5,
        _ => 0,
    }
}

fn to_schapter(chapter: &dto::Chapter) -> Result<SChapter, SourceError> {
    let name = chapter
        .number
        .map(|number| number.to_string())
        .or_else(|| chapter.number_text.clone())
        .or_else(|| chapter.title.clone())
        .ok_or_else(|| SourceError::Other("Chapter name missing".to_owned()))?;
    Ok(SChapter {
        url: format!("/v2/chapters/{}", chapter.id),
        name,
        #[expect(
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        chapter_number: chapter.number.map_or(0.0, |number| number as f32),
        date_upload: chapter
            .date
            .as_deref()
            .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
            .map_or(0, |date| date.timestamp_millis()),
        scanlator: chapter.group_name.clone(),
        ..SChapter::default()
    })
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

#[async_trait]
impl Source for MoeTruyenSuiCao {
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
        self.catalog(Self::popular_url(page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(Self::catalog_url(
            page,
            &[("sort", "updated_at".to_owned())],
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.catalog(Self::search_url(page, query, changes)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = manga.url.clone();
        let details = if fetch_details {
            let response: ApiResponse<MangaItem> = self
                .get_json(format!("{BASE_URL}/v2/manga/{manga_id}?include=genres"))
                .await?;
            let item = response
                .data
                .ok_or_else(|| SourceError::Other("Manga not found".to_owned()))?;
            to_smanga(&item)
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let response: ApiResponse<ChapterListData> = self
                .get_json(format!("{BASE_URL}/v2/manga/{manga_id}/chapters/aggregate"))
                .await?;
            response
                .data
                .map(|data| {
                    data.chapters
                        .iter()
                        .filter(|chapter| chapter.access.as_deref() == Some("public"))
                        .map(to_schapter)
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: ApiResponse<ChapterReaderData> =
            self.get_json(format!("{BASE_URL}{}", chapter.url)).await?;
        let data = response
            .data
            .ok_or_else(|| SourceError::Other("Chapter not found".to_owned()))?;
        Ok(data
            .page_urls
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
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
            let _ = tx.send(100).await;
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
    fn builds_the_catalog_urls() {
        assert_eq!(
            MoeTruyenSuiCao::popular_url(2),
            "https://moe.suicaodex.com/v2/manga/top?page=2&limit=20&sort_by=views&time=all_time"
        );
        assert_eq!(
            MoeTruyenSuiCao::catalog_url(1, &[("sort", "updated_at".to_owned())]),
            "https://moe.suicaodex.com/v2/manga?page=1&limit=20&sort=updated_at"
        );
    }

    #[test]
    fn reads_the_page_number_back_from_a_catalog_url() {
        assert_eq!(
            page_of("https://x/v2/manga?page=3&limit=20&sort=updated_at"),
            3
        );
        assert_eq!(page_of("https://x/v2/manga"), 1);
    }

    #[test]
    fn names_chapters_after_their_number_text_or_title() {
        let chapter: dto::Chapter = serde_json::from_value(serde_json::json!({
            "id": 5,
            "numberText": "12.5",
            "title": "extra",
            "groupName": "G",
        }))
        .expect("chapter");
        let built = to_schapter(&chapter).expect("chapter");
        assert_eq!(built.url, "/v2/chapters/5");
        assert_eq!(built.name, "12.5");
        assert_eq!(built.scanlator.as_deref(), Some("G"));
        assert_eq!(built.chapter_number, 0.0);
    }
}
