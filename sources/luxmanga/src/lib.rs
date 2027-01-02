#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod markdown;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use futures_util::future::try_join_all;
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use dto::{Chapter, Data, Genre, List, Metadata, Work, WorkId};

const BASE_URL: &str = "https://luxmanhwa.com";
const ROOT: &str = "https://luxmanhwa.com/";
const API_URL: &str = "https://api.luxmanhwa.com/";
const HOST: &str = "luxmanhwa.com";

pub struct Luxmanga {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<Genre>>>,
    show_paid: AtomicBool,
}

impl Luxmanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 9_066_204_719_461_145_317,
                name: "LuxManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("LuxManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
            show_paid: AtomicBool::new(false),
        }
    }

    async fn request(&self, url: &str, xhr: bool) -> Result<Response, SourceError> {
        let mut request = Request::get(url);
        request
            .headers
            .push(("Referer".to_owned(), ROOT.to_owned()));
        if xhr {
            request.headers.extend([
                ("Origin".to_owned(), BASE_URL.to_owned()),
                ("Accept".to_owned(), "*/*".to_owned()),
                ("Sec-Fetch-Site".to_owned(), "same-site".to_owned()),
                ("Sec-Fetch-Mode".to_owned(), "cors".to_owned()),
                ("Sec-Fetch-Dest".to_owned(), "empty".to_owned()),
            ]);
        }
        self.net.send(request).await?.success()
    }

    async fn get<T: DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let response = self.request(url.as_str(), true).await?;
        serde_json::from_slice(&response.body).map_err(|error| other(&error))
    }

    async fn ranking(&self, path: &str, limit: &str) -> Result<MangasPage, SourceError> {
        let url = api(&["works", path], &[("limit", limit)])?;
        let works: Data<Work> = self.get(url).await?;
        Ok(MangasPage {
            mangas: mangas(works.data)?,
            has_next_page: false,
        })
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|genres| genres.clone())
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        let response: Data<Genre> = self.get(api(&["genres"], &[])?).await?;
        let genres: Vec<_> = response
            .data
            .into_iter()
            .filter(|genre| genre.work_count > 0)
            .collect();
        if let Ok(mut cache) = self.genres.lock() {
            *cache = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(HOST) {
            return Ok(None);
        }
        let Some(mut segments) = url.path_segments() else {
            return Ok(None);
        };
        let (Some(section), Some(id)) =
            (segments.next(), segments.next().filter(|id| !id.is_empty()))
        else {
            return Ok(None);
        };
        let section = percent_decode_str(section).decode_utf8_lossy();
        let id = percent_decode_str(id).decode_utf8_lossy();
        let lookup = match section.as_ref() {
            "series" => api(&["resolve", "work", &id], &[])?,
            "reader" => api(&["chapters", &id], &[])?,
            _ => return Ok(None),
        };
        let result: WorkId = match self.get(lookup).await {
            Ok(result) => result,
            Err(SourceError::Http { code: 404 }) => return Ok(None),
            Err(error) => return Err(error),
        };
        self.details(&result.work_id).await.map(Some)
    }

    async fn details(&self, id: &str) -> Result<SManga, SourceError> {
        let (metadata, work, genres): (Metadata, Work, Data<Genre>) = tokio::try_join!(biased;
            self.get(api(&["works", id, "metadata"], &[])?),
            self.get(api(&["works", id], &[])?),
            self.get(api(&["works", id, "genres"], &[])?),
        )?;
        let mut manga = work.into_manga(&api(&[], &[])?, Some(metadata), genres.data);
        manga.initialized = true;
        Ok(manga)
    }

    async fn chapter_page(&self, id: &str, page: i32) -> Result<List<Chapter>, SourceError> {
        let url = api(
            &["works", id, "chapters"],
            &[
                ("page", &page.to_string()),
                ("limit", "100"),
                ("order", "desc"),
            ],
        )?;
        self.get(url).await
    }

    async fn chapters(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let first = self.chapter_page(id, 1).await?;
        let rest =
            try_join_all((2..=first.meta.total_pages).map(|page| self.chapter_page(id, page)));
        let show_paid = self.show_paid.load(Ordering::Relaxed);
        Ok(first
            .data
            .into_iter()
            .chain(rest.await?.into_iter().flat_map(|page| page.data))
            .filter(|chapter| show_paid || chapter.coins == 0)
            .map(Chapter::into_chapter)
            .collect())
    }

    fn paid_preference(&self) -> Preference {
        Preference::SwitchPreference {
            key: Some("show_paid_chapters".to_owned()),
            title: Some("Show paid chapters".to_owned()),
            summary: Some(
                "List chapters the site sells for points, shown as locked. They can't be read here."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.show_paid.load(Ordering::Relaxed)),
            default: false,
        }
    }
}

fn other(error: &impl std::fmt::Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn api(segments: &[&str], parameters: &[(&str, &str)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(API_URL).map_err(|error| other(&error))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("Invalid API base URL".to_owned()))?
        .extend(segments);
    if !parameters.is_empty() {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(parameters.iter().copied())
            .finish()
            .replace('+', "%20");
        url.set_query(Some(&query));
    }
    Ok(url)
}

fn search_url(page: i32, query: &str, genre: Option<&str>) -> Result<Url, SourceError> {
    let page = page.to_string();
    let query = query.trim();
    if !query.is_empty() {
        api(
            &["works"],
            &[("search", query), ("limit", "24"), ("page", &page)],
        )
    } else if let Some(genre) = genre {
        api(
            &["genres", genre, "works"],
            &[("limit", "20"), ("page", &page)],
        )
    } else {
        api(&["works"], &[("limit", "24"), ("page", &page)])
    }
}

fn mangas(works: Vec<Work>) -> Result<Vec<SManga>, SourceError> {
    let base = api(&[], &[])?;
    Ok(works
        .into_iter()
        .map(|work| work.into_manga(&base, None, Vec::new()))
        .collect())
}

#[async_trait]
impl Source for Luxmanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(vec![
                Filter::Header {
                    name: "Text search ignores the genre".to_owned(),
                },
                Filter::Select {
                    name: "Genre".to_owned(),
                    values: std::iter::once("All".to_owned())
                        .chain(genres.into_iter().map(|genre| genre.name_en))
                        .collect(),
                    default: 0,
                },
            ]);
        }
        let _preload = self.load_genres().await;
        Ok(vec![Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![self.paid_preference()])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(show) = value
        {
            self.show_paid.store(show, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.ranking("most-read", "20").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.ranking("latest-updates", "24").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let mut genre = None;
        if query.trim().is_empty()
            && let Some(index) = filters
                .iter()
                .find(|change| change.position == 1)
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .and_then(|state| state.checked_sub(1))
        {
            let genres = match self.cached_genres() {
                Some(genres) => genres,
                None => self.load_genres().await.unwrap_or_default(),
            };
            genre = genres.into_iter().nth(index).map(|genre| genre.slug);
        }
        let list: List<Work> = self.get(search_url(page, query, genre.as_deref())?).await?;
        Ok(MangasPage {
            mangas: mangas(list.data)?,
            has_next_page: page < list.meta.total_pages,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = &manga.url;
        let (details, chapters) = match (fetch_details, fetch_chapters) {
            (true, true) => {
                let (details, chapters) = tokio::try_join!(self.details(id), self.chapters(id))?;
                (Some(details), chapters)
            }
            (true, false) => (Some(self.details(id).await?), chapters),
            (false, true) => (None, self.chapters(id).await?),
            (false, false) => return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned(),
            )),
        };
        if let Some(details) = details {
            manga = details;
            manga.initialized = true;
        }
        Ok(MangaUpdate {
            manga,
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
            manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/reader/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter: Chapter = self.get(api(&["chapters", &chapter.url], &[])?).await?;
        let base = api(&[], &[])?;
        (0..)
            .zip(chapter.images)
            .map(|(index, path)| {
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(base.join(&path).map_err(|error| other(&error))?.into()),
                    music_key: None,
                })
            })
            .collect()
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.request(url, false).await?.into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_encodes_ids_as_single_path_segments() {
        let url = api(&["works", "a/b?"], &[]).unwrap();
        assert_eq!(url.as_str(), format!("{API_URL}works/a%2Fb%3F"));
    }

    #[test]
    fn keyword_search_takes_precedence_over_genre() {
        let url = search_url(2, " A + B ", Some("fantasy")).unwrap();
        assert_eq!(
            url.as_str(),
            format!("{API_URL}works?search=A%20%2B%20B&limit=24&page=2")
        );
        let url = search_url(3, "", Some("fantasy")).unwrap();
        assert_eq!(
            url.as_str(),
            format!("{API_URL}genres/fantasy/works?limit=20&page=3")
        );
    }
}
