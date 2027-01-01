#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use chrono::TimeZone;
use chrono_tz::America::Sao_Paulo;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    BrowseResponse, ChapterDetailsResponse, GenreListResponse, GenreResponse, LatestResponse,
    MangaDetailsResponse, MangaDto, SearchResponse, blank_manga, join_names,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangaflix.net";
const API_URL: &str = "https://api.mangaflix.net/v1";
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";
const GENRE_GROUP: &str = "Gêneros";
const PAGE_SIZE: i32 = 20;
const DATE_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.3fZ";
const QUERY_ENCODED: &[u8] = b" !\"#$&'(),/:;<=>?@[]\\^`{|}~";

#[derive(Clone)]
struct Genre {
    name: String,
    id: String,
}

pub struct Mangaflix {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl Mangaflix {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_813_136_769_153_267_900,
                name: "MangaFlix".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaFlix ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            genres: Mutex::new(None),
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        let url = format!("{API_URL}/genres?include_adult=true&selected_language=pt-br");
        let response: GenreListResponse = self.get_json(&url).await?;
        let genres = response
            .data
            .into_iter()
            .map(|item| Genre {
                name: item.name,
                id: item.id,
            })
            .collect();
        Ok(genres)
    }

    async fn popular_mangas(&self) -> Result<MangasPage, SourceError> {
        let response: BrowseResponse = self.get_json(&format!("{API_URL}/browse")).await?;
        let items = response
            .data
            .into_iter()
            .find(|section| section.key == "most-read")
            .and_then(|section| section.items);
        let mangas = match items {
            Some(items) => serde_json::from_value::<Vec<MangaDto>>(items)
                .map_err(|error| SourceError::Other(format!("json: {error}")))?
                .into_iter()
                .map(MangaDto::into_manga)
                .collect(),
            None => Vec::new(),
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn genre_mangas(&self, page: i32, genre_id: &str) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_SIZE;
        let url = format!(
            "{API_URL}/genres/{genre_id}/mangas/?offset={offset}&limit={PAGE_SIZE}&include_adult=true"
        );
        let response: GenreResponse = self.get_json(&url).await?;
        let total = response.metadata.map_or(0, |metadata| metadata.total);
        let returned = i64::try_from(response.data.len()).unwrap_or(i64::MAX);
        let has_next_page = i64::from(offset) + returned < total;
        Ok(MangasPage {
            mangas: response
                .data
                .into_iter()
                .map(MangaDto::into_manga)
                .collect(),
            has_next_page,
        })
    }
}

fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte <= 0x20 || byte >= 0x7f || QUERY_ENCODED.contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn substring_after_last(value: &str) -> &str {
    value.rsplit('/').next().unwrap_or(value)
}

fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(local) = NaiveDateTime::parse_from_str(raw, DATE_FORMAT) else {
        return 0;
    };
    Sao_Paulo
        .from_local_datetime(&local)
        .earliest()
        .map_or(0, |zoned| zoned.timestamp_millis())
}

fn genre_group(genres: &[Genre]) -> Filter {
    Filter::Group {
        name: GENRE_GROUP.to_owned(),
        filters: genres
            .iter()
            .map(|genre| Filter::CheckBox {
                name: genre.name.clone(),
                default: false,
            })
            .collect(),
    }
}

fn selected_genre_id(filters: &[FilterChange], genres: &[Genre]) -> Option<String> {
    let mut checked = vec![false; genres.len()];
    for change in filters.iter().filter(|change| change.position == 0) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(state) = inner.check_box_state else {
            continue;
        };
        if let Some(slot) = usize::try_from(inner.position)
            .ok()
            .and_then(|index| checked.get_mut(index))
        {
            *slot = state;
        }
    }
    checked
        .iter()
        .position(|state| *state)
        .and_then(|index| genres.get(index))
        .map(|genre| genre.id.clone())
}

#[async_trait]
impl Source for Mangaflix {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(vec![genre_group(&genres)]);
        }
        if let Ok(genres) = self.load_genres().await
            && let Ok(mut guard) = self.genres.lock()
        {
            *guard = Some(genres);
        }
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.popular_mangas().await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response: LatestResponse = self
            .get_json(&format!(
                "{API_URL}/latest-releases?selected_language=pt-br"
            ))
            .await?;
        Ok(MangasPage {
            mangas: response
                .data
                .into_iter()
                .map(MangaDto::into_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres().unwrap_or_default();
        if !query.is_empty() {
            let url = format!(
                "{API_URL}/search/mangas?query={}&selected_language=pt-br",
                query_component(query)
            );
            let response: SearchResponse = self.get_json(&url).await?;
            let pairs: Vec<(String, String)> = genres
                .iter()
                .map(|genre| (genre.name.clone(), genre.id.clone()))
                .collect();
            let mangas = response
                .data
                .works
                .into_iter()
                .map(|work| work.into_manga(&pairs))
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        match selected_genre_id(filters, &genres) {
            Some(genre_id) => self.genre_mangas(page, &genre_id).await,
            None => self.latest(page).await,
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = substring_after_last(&manga.url).to_owned();
        let response: MangaDetailsResponse =
            self.get_json(&format!("{API_URL}/mangas/{id}")).await?;
        let details = response.data;
        let author = details
            .chapters
            .first()
            .and_then(|chapter| chapter.owners.first())
            .map(|owner| owner.name.clone());
        let genres: Vec<String> = details.genres.into_iter().map(|genre| genre.name).collect();
        let updated = SManga {
            title: Some(details.name),
            thumbnail_url: details.poster.and_then(|poster| poster.default_url),
            description: details.description,
            author,
            genre: join_names(&genres),
            initialized: true,
            ..blank_manga(manga.url)
        };
        let chapters = details
            .chapters
            .into_iter()
            .map(dto::ChapterDto::into_chapter)
            .collect();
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = substring_after_last(&chapter.url);
        let response: ChapterDetailsResponse = self
            .get_json(&format!("{API_URL}/chapters/{id}?selected_language=pt-br"))
            .await?;
        Ok(response
            .data
            .images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.default_url),
                music_key: None,
            })
            .collect())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page without image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_sao_paulo_local_times() {
        assert_eq!(
            parse_chapter_date(Some("2024-03-01T12:00:00.000Z")),
            1_709_305_200_000
        );
        assert_eq!(parse_chapter_date(Some("yesterday")), 0);
        assert_eq!(parse_chapter_date(None), 0);
    }

    #[test]
    fn ids_come_after_the_last_slash() {
        assert_eq!(substring_after_last("/br/manga/abc"), "abc");
        assert_eq!(substring_after_last("abc"), "abc");
    }
}
