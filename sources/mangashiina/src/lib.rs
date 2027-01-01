#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    CatalogDto, ChaptersDto, DetailsDto, FilterData, PagesDto, SeriesRefDto, manga_memo,
};
use crate::filters::{
    filter_data, genre_filter, genre_matches, normalized, selected_type, sort_filter, sort_mangas,
    sort_state, type_filter,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangamukai.com";
const API_PATH: &str = "/wp-json/mangamukai/v1";
const WP_PATH: &str = "/wp-json/wp/v2";
const SOURCE_ID: i64 = 711_368_877_221_654_433;
const SOURCE_NAME: &str = "Manga Mukai";
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const MANGA_ID_MEMO: &str = "id";

pub struct MangaMukai {
    info: SourceInfo,
    net: Net,
    filter_data: Mutex<Option<FilterData>>,
}

impl MangaMukai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|data| data.clone())
    }

    fn store_filter_data(&self, data: FilterData) {
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data);
        }
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn api_url(path: &str) -> String {
        format!("{BASE_URL}{API_PATH}{path}")
    }

    async fn fetch_catalog(&self) -> Result<Vec<dto::MangaDto>, SourceError> {
        let catalog: CatalogDto = self.get(&Self::api_url("/catalog")).await?;
        Ok(catalog.mangas)
    }

    fn query_words(query: &str) -> Vec<String> {
        normalized(query)
            .split_whitespace()
            .map(str::to_owned)
            .filter(|word| !word.is_empty())
            .collect()
    }

    async fn search_with(
        &self,
        query: &str,
        sort: Option<usize>,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let words = Self::query_words(query);
        let data = self.cached_filter_data();
        let genres = data
            .as_ref()
            .map_or_else(Vec::new, |data| data.genres.clone());
        let chosen_type = data
            .as_ref()
            .and_then(|data| selected_type(changes, &data.types));
        let mangas = self
            .fetch_catalog()
            .await?
            .into_iter()
            .filter(|manga| {
                let title = normalized(&manga.titulo);
                words.iter().all(|word| title.contains(word))
                    && chosen_type
                        .as_ref()
                        .is_none_or(|kind| manga.tipo.as_ref() == Some(kind))
                    && genre_matches(changes, &genres, &manga.genres)
            })
            .collect();
        let state = sort.unwrap_or_else(|| sort_state(changes));
        Ok(MangasPage {
            mangas: sort_mangas(mangas, state)
                .iter()
                .map(dto::MangaDto::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        let id = manga
            .memo
            .get(MANGA_ID_MEMO)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .or_else(|| (!manga.url.starts_with('/')).then(|| manga.url.clone()));
        id.map_or_else(
            || format!("{BASE_URL}{}", manga.url),
            |id| format!("{BASE_URL}/manga/{id}"),
        )
    }

    async fn manga_id(&self, manga: &SManga) -> Result<String, SourceError> {
        if let Some(id) = manga
            .memo
            .get(MANGA_ID_MEMO)
            .and_then(serde_json::Value::as_str)
        {
            return Ok(id.to_owned());
        }
        self.resolve_manga_id(&manga.url).await
    }

    async fn resolve_manga_id(&self, url: &str) -> Result<String, SourceError> {
        if url.chars().all(|ch| ch.is_ascii_digit()) {
            return Ok(url.to_owned());
        }
        let trimmed = url.trim_end_matches('/');
        let slug = trimmed.rsplit('/').next().unwrap_or_default();
        let categories: Vec<IdDto> = self
            .get(&format!(
                "{BASE_URL}{WP_PATH}/categories?slug={slug}&_fields=id"
            ))
            .await?;
        let category = categories.first().ok_or_else(|| {
            SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
        })?;
        let posts: Vec<SeriesRefDto> = self
            .get(&format!(
                "{BASE_URL}{WP_PATH}/posts?categories={}&per_page=1&_fields=ero_seri",
                category.id
            ))
            .await?;
        posts
            .first()
            .map(|post| post.ero_seri.clone())
            .ok_or_else(|| {
                SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
            })
    }
}

#[derive(serde::Deserialize)]
struct IdDto {
    id: i32,
}

#[async_trait]
impl Source for MangaMukai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let Some(data) = self.cached_filter_data() else {
            if let Ok(catalog) = self.fetch_catalog().await {
                self.store_filter_data(filter_data(&catalog));
            }
            return Ok(vec![
                sort_filter(0),
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: FILTER_HINT.to_owned(),
                },
            ]);
        };
        Ok(vec![
            sort_filter(0),
            type_filter(&data.types),
            genre_filter(&data.genres),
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
        self.search_with("", Some(filters::VIEWS), &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.search_with("", Some(filters::UPDATED), &[]).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_with(query, None, changes).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = self.manga_id(&manga).await?;
        let details = if fetch_details {
            let details: DetailsDto = self.get(&Self::api_url(&format!("/manga/{id}"))).await?;
            details.to_smanga(&manga.url)
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            let list: ChaptersDto = self
                .get(&Self::api_url(&format!("/series/{id}/chapters")))
                .await?;
            list.chapters
                .iter()
                .rev()
                .map(dto::ChapterDto::to_schapter)
                .collect()
        } else {
            chapters
        };
        let mut updated = details;
        updated.memo = manga_memo(&id);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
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
            .map(|chapter| {
                Some(if chapter.url.starts_with('/') {
                    format!("{BASE_URL}{}", chapter.url)
                } else {
                    format!("{BASE_URL}/read/{}", chapter.url)
                })
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.url.starts_with('/') {
            return Err(SourceError::Other("Refresh chapter list".to_owned()));
        }
        let response = self
            .net
            .send(Request::get(Self::api_url(&format!(
                "/chapters/content?id={}",
                chapter.url
            ))))
            .await?;
        if response.code == 401 {
            return Ok(Vec::new());
        }
        if !response.is_success() {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let pages: PagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(pages
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.clone()),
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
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

    #[test]
    fn normalizes_search_words() {
        assert_eq!(
            MangaMukai::query_words("  Reencarnación  Love "),
            vec!["reencarnacion", "love"]
        );
    }

    #[test]
    fn builds_api_urls() {
        assert_eq!(
            MangaMukai::api_url("/catalog"),
            "https://mangamukai.com/wp-json/mangamukai/v1/catalog"
        );
        assert_eq!(
            MangaMukai::api_url("/chapters/content?id=48253"),
            "https://mangamukai.com/wp-json/mangamukai/v1/chapters/content?id=48253"
        );
    }

    #[test]
    fn selects_only_known_filter_positions() {
        assert_eq!(filters::GENRE_FILTER, 2);
        assert_eq!(filters::SORT_FILTER, 0);
        assert_eq!(filters::TYPE_FILTER, 1);
        let normalized_title = normalized("Ñandú");
        assert_eq!(normalized_title, "nandu");
    }
}
