#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dto::{Chapter, PagesWrapper, RecentChaptersResponse, Series, SeriesWrapper};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://shademanga.com";
const SOURCE_ID: i64 = 5_649_269_152_264_667_286;
const SEARCH_LIMIT: i32 = 120;
const FILTER_RETRY_HINT: &str = "Presione 'Reiniciar' para intentar cargar los filtros.";
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";

pub struct ShadowManga {
    info: SourceInfo,
    net: Net,
    tags: Mutex<Option<Vec<String>>>,
}

impl ShadowManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Shadow Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Shadow Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            tags: Mutex::new(None),
        }
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    fn cached_tags(&self) -> Option<Vec<String>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_tags(&self) -> Result<Vec<String>, SourceError> {
        if let Some(tags) = self.cached_tags() {
            return Ok(tags);
        }
        let tags: Vec<String> = self
            .get_json(&format!("{BASE_URL}/api/series-locales/tags"))
            .await?;
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(tags.clone());
        }
        Ok(tags)
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn sorted_tags(tags: &[String]) -> Vec<String> {
    let mut sorted = tags.to_vec();
    sorted.sort();
    sorted
}

fn filter_list(tags: Option<&[String]>) -> Vec<Filter> {
    let mut filters = vec![Filter::CheckBox {
        name: "Mostrar contenido adulto".to_owned(),
        default: false,
    }];
    match tags {
        Some(tags) if !tags.is_empty() => filters.push(Filter::Group {
            name: "Géneros".to_owned(),
            filters: sorted_tags(tags)
                .into_iter()
                .map(|tag| Filter::TriState {
                    name: tag,
                    default: TriState::Ignore,
                })
                .collect(),
        }),
        _ => filters.push(Filter::Header {
            name: FILTER_RETRY_HINT.to_owned(),
        }),
    }
    if tags.is_none() {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

fn selected_genres(filters: &[FilterChange], tags: &[String], include: bool) -> Vec<String> {
    filters
        .iter()
        .filter(|change| change.position == 1)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|change| match change.tri_state {
            Some(TriState::Include) => include,
            Some(TriState::Exclude) => !include,
            _ => false,
        })
        .filter_map(|change| usize::try_from(change.position).ok())
        .filter_map(|index| tags.get(index).cloned())
        .collect()
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn search_url(query: &str, include_adult: bool, included: &[String]) -> String {
    let mut url = format!(
        "{BASE_URL}/api/series-locales/search-candidates?q={}&includeAdult={include_adult}&showSinPortada=false&take={SEARCH_LIMIT}",
        query_encode(query)
    );
    for tag in included {
        url.push_str("&tags=");
        url.push_str(&query_encode(tag));
    }
    url
}

fn chapter_url(chapter: &SChapter) -> String {
    let id = chapter.url.split('/').nth(1).unwrap_or_default();
    format!("{BASE_URL}/reader/local/{id}")
}

#[async_trait]
impl Source for ShadowManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let Some(tags) = self.cached_tags() else {
            let _preload = self.load_tags().await;
            return Ok(filter_list(None));
        };
        Ok(filter_list(Some(&tags)))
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
        let result: Vec<SeriesWrapper> = self
            .get_json(&format!("{BASE_URL}/api/series-locales/popular"))
            .await?;
        let mut mangas = Vec::new();
        for series in result.into_iter().flat_map(|wrapper| wrapper.series) {
            if !mangas
                .iter()
                .any(|manga: &SManga| manga.url == series.id.to_string())
            {
                mangas.push(series.to_smanga());
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let result: RecentChaptersResponse = self
            .get_json(&format!(
                "{BASE_URL}/api/series-locales/capitulos/recientes?page={page}&pageSize=24"
            ))
            .await?;
        let mut mangas = Vec::new();
        for item in result.items {
            let manga = item.serie.to_smanga();
            if !mangas
                .iter()
                .any(|existing: &SManga| existing.url == manga.url)
            {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: result.page < result.total_pages,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let has_group = filters
            .iter()
            .any(|change| change.position == 1 && change.group_change.is_some());
        let tags = if has_group {
            sorted_tags(&self.load_tags().await.unwrap_or_default())
        } else {
            Vec::new()
        };
        let include_adult = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.check_box_state)
            .unwrap_or(false);
        let included = selected_genres(filters, &tags, true);
        let excluded = selected_genres(filters, &tags, false);
        let result: Vec<Series> = self
            .get_json(&search_url(query, include_adult, &included))
            .await?;
        let mut mangas: Vec<SManga> = result
            .into_iter()
            .filter(|series| {
                excluded.is_empty()
                    || series
                        .genre_list()
                        .iter()
                        .all(|genre| !excluded.iter().any(|item| item == genre))
            })
            .map(|series| series.to_smanga())
            .collect();
        mangas.sort_by(|a, b| a.title.cmp(&b.title));
        Ok(MangasPage {
            mangas,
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
        let series: Series = self
            .get_json(&format!("{BASE_URL}/api/series-locales/{}", manga.url))
            .await?;
        let mut ordered: Vec<&Chapter> = series.chapters.iter().collect();
        ordered.sort_by(|a, b| b.number.total_cmp(&a.number));
        let chapters: Vec<SChapter> = ordered
            .into_iter()
            .map(|chapter| chapter.to_schapter(series.id))
            .collect();
        let mut details = series.to_smanga_details();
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}/serie/local/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = chapter.url.split('/').next().unwrap_or_default();
        let chapter_id = chapter.url.split('/').nth(1).unwrap_or_default();
        let result: PagesWrapper = self
            .get_json(&format!(
                "{BASE_URL}/api/series-locales/{manga_id}/capitulos/{chapter_id}/paginas"
            ))
            .await?;
        Ok(result
            .paginas
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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
        let fetched = self.fetch_file(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_use_percent_twenty_for_spaces() {
        assert_eq!(query_encode("a b"), "a%20b");
        assert_eq!(query_encode("Acción"), "Acci%C3%B3n");
    }

    #[test]
    fn tags_sort_like_kotlin_natural_order() {
        assert_eq!(
            sorted_tags(&[
                "Romance".to_owned(),
                "Acción".to_owned(),
                "Drama".to_owned()
            ]),
            vec!["Acción", "Drama", "Romance"]
        );
    }

    #[test]
    fn the_filter_list_falls_back_until_tags_load() {
        let fallback = filter_list(None);
        assert_eq!(fallback.len(), 4);
        let loaded = filter_list(Some(&["Yuri".to_owned(), "Ahegao".to_owned()]));
        assert_eq!(loaded.len(), 2);
    }
}
