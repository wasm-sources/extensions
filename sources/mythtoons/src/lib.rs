#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod markdown;
mod rsc;

use std::cmp::Reverse;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{DetailsPageDto, MangaDto, ReaderPageDto, ViewsDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mythtoons.org";
const SOURCE_ID: i64 = 4_095_669_960_873_681_987;
const PAGE_SIZE: usize = 50;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const STATUS_OPTIONS: &[&str] = &["All", "Ongoing", "Completed", "Hiatus"];

pub struct MythToons {
    info: SourceInfo,
    net: Net,
}

impl MythToons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Myth Toons".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Myth Toons ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn api_url(endpoint: &str) -> String {
        format!("{BASE_URL}/api/{endpoint}")
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_catalogue(&self) -> Result<Vec<MangaDto>, SourceError> {
        let list: Vec<MangaDto> = self.get_json(Self::api_url("manga-list")).await?;
        Ok(list.into_iter().filter(|manga| !manga.is_novel()).collect())
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_details(&self, url: String) -> Result<crate::dto::DetailsDto, SourceError> {
        let doc = self.get_document(url).await?;
        let page: DetailsPageDto =
            rsc::extract_document(&doc, &|value| value.get("dataDetails").is_some())?;
        Ok(page.data_details)
    }

    async fn fetch_reader(&self, url: String) -> Result<crate::dto::ReaderDto, SourceError> {
        let doc = self.get_document(url).await?;
        let page: ReaderPageDto =
            rsc::extract_document(&doc, &|value| value.get("dataRead").is_some())?;
        Ok(page.data_read)
    }

    async fn get_popular_ranking(
        &self,
    ) -> Result<std::collections::HashMap<String, i64>, SourceError> {
        let views: Vec<ViewsDto> = self
            .get_json(format!(
                "{}?limit=1000&orderBy=view_count",
                Self::api_url("manga-views")
            ))
            .await?;
        Ok(views
            .into_iter()
            .map(|entry| (entry.id, entry.view_count))
            .collect())
    }
}

fn status_value(changes: &[FilterChange]) -> Option<String> {
    let state = changes
        .iter()
        .filter(|change| change.position == 0)
        .find_map(|change| {
            change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
        })
        .unwrap_or(0);
    STATUS_OPTIONS
        .get(state)
        .filter(|_| state > 0)
        .map(|label| label.to_lowercase())
}

fn genre_choices(catalogue: &[MangaDto]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut genres: Vec<String> = catalogue
        .iter()
        .flat_map(|manga| manga.genres.iter())
        .filter(|genre| {
            let folded = genre.to_lowercase();
            if seen.contains(&folded) {
                false
            } else {
                seen.push(folded);
                true
            }
        })
        .cloned()
        .collect();
    genres.sort_by_key(|genre| genre.to_lowercase());
    genres
}

fn genre_value(changes: &[FilterChange], catalogue: &[MangaDto]) -> Option<String> {
    let state = changes
        .iter()
        .filter(|change| change.position == 1)
        .find_map(|change| {
            change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
        })
        .unwrap_or(0);
    if state == 0 {
        return None;
    }
    genre_choices(catalogue).get(state - 1).cloned()
}

#[async_trait]
impl Source for MythToons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let ranking = self.get_popular_ranking().await?;
        let mut catalogue = self.fetch_catalogue().await?;
        catalogue.sort_by_key(|manga| Reverse(ranking.get(&manga.id).copied().unwrap_or(0)));
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: catalogue
                .iter()
                .map(|manga| manga.to_smanga(&base))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1)
            .max(0)
            .saturating_mul(i32::try_from(PAGE_SIZE).unwrap_or(50));
        let url = format!(
            "{}?limit={}&offset={offset}",
            Self::api_url("manga-list"),
            PAGE_SIZE + 1
        );
        let list: Vec<MangaDto> = self.get_json(url).await?;
        let has_next_page = list.len() > PAGE_SIZE;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: list
                .into_iter()
                .take(PAGE_SIZE)
                .filter(|manga| !manga.is_novel())
                .map(|manga| manga.to_smanga(&base))
                .collect(),
            has_next_page,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let catalogue = self.fetch_catalogue().await?;
        let status = status_value(filters);
        let genre = genre_value(filters, &catalogue);
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: catalogue
                .iter()
                .filter(|manga| manga.matches(query.trim(), status.as_deref(), genre.as_deref()))
                .map(|manga| manga.to_smanga(&base))
                .collect(),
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
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let details = self
            .fetch_details(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: details.to_smanga(&base),
            chapters: details.to_schapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let reader = self
            .fetch_reader(format!("{BASE_URL}{}", chapter.url))
            .await?;
        if reader.is_locked {
            return Ok(Vec::new());
        }
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut pages = Vec::with_capacity(reader.pages.len());
        for (index, path) in reader.pages.iter().enumerate() {
            let image_url = base
                .join(path)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_string()),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

    fn manga(id: &str, genres: &[&str]) -> MangaDto {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "title": id,
            "contentKind": "manga",
            "genres": genres
        }))
        .expect("manga")
    }

    #[test]
    fn status_values_skip_the_all_option() {
        assert_eq!(status_value(&[]), None);
        assert_eq!(
            status_value(&[FilterChange {
                position: 0,
                select_state: Some(2),
                check_box_state: None,
                text_state: None,
                tri_state: None,
                sort_state: None,
                group_change: None
            }]),
            Some("completed".to_owned())
        );
    }

    #[test]
    fn genre_choices_are_deduplicated_by_case_and_sorted() {
        let catalogue = vec![
            manga("a", &["Yaoi", "Age Gap"]),
            manga("b", &["age gap", "BL"]),
        ];
        assert_eq!(
            genre_choices(&catalogue),
            vec!["Age Gap".to_owned(), "BL".to_owned(), "Yaoi".to_owned()]
        );
        assert_eq!(genre_value(&[], &catalogue), None);
        assert_eq!(
            genre_value(
                &[FilterChange {
                    position: 1,
                    select_state: Some(2),
                    check_box_state: None,
                    text_state: None,
                    tri_state: None,
                    sort_state: None,
                    group_change: None
                }],
                &catalogue
            ),
            Some("BL".to_owned())
        );
    }

    #[test]
    fn latest_urls_carry_the_page_limit_and_offset() {
        assert_eq!(
            format!(
                "{}?limit={}&offset={}",
                MythToons::api_url("manga-list"),
                PAGE_SIZE + 1,
                PAGE_SIZE
            ),
            "https://mythtoons.org/api/manga-list?limit=51&offset=50"
        );
    }
}
