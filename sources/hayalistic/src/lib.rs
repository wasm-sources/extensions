mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response, nextjs};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterListDto, OptionDto, ReaderDto, SelectDto, SeriesDetailsDto, SeriesDto, SeriesListDto,
    select_options,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hayalistic.online";
const SOURCE_ID: i64 = 546_920_749_196_078_093;
const IMAGE_REFRESH_MS: i64 = 10 * 60 * 1000;
const CHAPTER_PAGE_LIMIT: &str = "50";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Popüler", "popular"),
    ("Son Güncellenen", "updated"),
    ("Yeni Eklenen", "new"),
    ("A-Z", "az"),
];
const SORT_POSITION: usize = 0;

struct Refreshed {
    chapter_url: String,
    fetched_at: i64,
    images: Vec<String>,
}

#[derive(Default)]
struct SearchOptions {
    sort: Option<&'static str>,
    genre: Option<String>,
    completed: bool,
}

pub struct Hayalistic {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<OptionDto>>>,
    refreshed: Mutex<Option<Refreshed>>,
}

impl Hayalistic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hayalistic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hayalistic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genres: Mutex::new(None),
            refreshed: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<OptionDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_rsc(&self, path: &str) -> Result<Response, SourceError> {
        let url = rsc_url(path)?;
        self.net
            .send(Request::get(url.as_str()).header("RSC", "1"))
            .await?
            .success()
    }

    async fn series_page(
        &self,
        page: i32,
        sort: &str,
        extra: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut query: Vec<(&str, String)> = vec![("sort", sort.to_owned())];
        query.extend(extra.iter().cloned());
        query.push(("page", page.to_string()));
        let result: SeriesListDto = self.get_json(api_url(&["series"], &query)?).await?;
        Ok(MangasPage {
            mangas: result
                .items
                .iter()
                .filter(|series| !series.is_novel())
                .map(SeriesDto::to_smanga)
                .collect(),
            has_next_page: result.pagination.page < result.pagination.pages,
        })
    }

    async fn fetch_details(&self, slug: &str) -> Result<SeriesDto, SourceError> {
        let details: SeriesDetailsDto = self.get_json(api_url(&["series", slug], &[])?).await?;
        Ok(details.item)
    }

    async fn fetch_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let query = [
                ("page", page.to_string()),
                ("limit", CHAPTER_PAGE_LIMIT.to_owned()),
            ];
            let url = api_url(&["series", slug, "chapters"], &query)?;
            let result: ChapterListDto = self.get_json(url).await?;
            chapters.extend(result.items.iter().map(|chapter| chapter.to_schapter(slug)));
            if !result.has_more {
                return Ok(chapters);
            }
            page += 1;
        }
    }

    async fn fetch_images(&self, chapter_url: &str) -> Result<Vec<String>, SourceError> {
        let response = self.fetch_rsc(chapter_url).await?;
        let reader: Option<ReaderDto> =
            nextjs::extract_optional(content_type(&response), &response.body, is_reader_payload)?;
        reader
            .map(|reader| reader.images)
            .ok_or_else(|| SourceError::Other("Bölüm bulunamadı, bölüm listesini yenileyin".into()))
    }

    async fn refreshed_images(&self, chapter_url: &str) -> Result<Vec<String>, SourceError> {
        let now = (self.now)();
        if let Ok(guard) = self.refreshed.lock()
            && let Some(entry) = guard.as_ref()
            && entry.chapter_url == chapter_url
            && now - entry.fetched_at < IMAGE_REFRESH_MS
        {
            return Ok(entry.images.clone());
        }
        let images = self.fetch_images(chapter_url).await?;
        if let Ok(mut guard) = self.refreshed.lock() {
            *guard = Some(Refreshed {
                chapter_url: chapter_url.to_owned(),
                fetched_at: now,
                images: images.clone(),
            });
        }
        Ok(images)
    }

    async fn refresh_image(&self, reference: &str) -> Result<Response, SourceError> {
        let (index, chapter_url) = reference
            .split_once(',')
            .ok_or_else(|| SourceError::Other("image reference without chapter".to_owned()))?;
        let images = self.refreshed_images(chapter_url).await?;
        let image = index
            .parse::<usize>()
            .ok()
            .and_then(|index| images.get(index))
            .ok_or_else(|| SourceError::Other("Sayfa bulunamadı, bölümü yeniden açın".into()))?;
        self.net.send(Request::get(image.as_str())).await
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let response = self.fetch_rsc("/series").await?;
        let select: Option<SelectDto> =
            nextjs::extract_optional(content_type(&response), &response.body, is_genre_select)?;
        let select = select.ok_or_else(nextjs::missing_payload)?;
        let options = select_options(&select.children)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(options);
        }
        Ok(())
    }

    fn search_options(&self, changes: &[FilterChange]) -> SearchOptions {
        let genres = self.cached_genres();
        let genre_position = genres.as_ref().map(|_| SORT_POSITION + 1);
        let completed_position = genre_position.map_or(SORT_POSITION + 1, |position| position + 1);
        let mut options = SearchOptions::default();
        for change in changes {
            let position = usize::try_from(change.position).ok();
            if position == Some(SORT_POSITION) {
                options.sort = select_value(change)
                    .and_then(|index| SORT_OPTIONS.get(index))
                    .map(|(_, value)| *value);
            } else if position.is_some() && position == genre_position {
                options.genre = select_value(change)
                    .and_then(|index| genres.as_ref()?.get(index))
                    .map(|option| option.value.clone())
                    .filter(|value| !value.is_empty());
            } else if position == Some(completed_position) {
                options.completed = change.check_box_state == Some(true);
            }
        }
        options
    }
}

fn select_value(change: &FilterChange) -> Option<usize> {
    change
        .select_state
        .and_then(|index| usize::try_from(index).ok())
}

fn filter_list(genres: Option<&[OptionDto]>) -> Vec<Filter> {
    let sort = Filter::Select {
        name: "Sıralama".to_owned(),
        values: SORT_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    };
    let completed = Filter::CheckBox {
        name: "Tamamlanan".to_owned(),
        default: false,
    };
    match genres {
        Some(genres) => vec![
            sort,
            Filter::Select {
                name: "Tür".to_owned(),
                values: genres.iter().map(|genre| genre.name.clone()).collect(),
                default: 0,
            },
            completed,
        ],
        None => vec![
            sort,
            completed,
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ],
    }
}

fn is_reader_payload(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.contains_key("imagePageIds") && object.contains_key("images"))
}

fn is_genre_select(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.get("name").and_then(Value::as_str) == Some("genre"))
}

fn content_type(response: &Response) -> &str {
    response.header("content-type").unwrap_or_default()
}

fn api_url(segments: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = base_url()?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
        path.push("api").extend(segments);
    }
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
    }
    Ok(url)
}

fn rsc_url(path: &str) -> Result<Url, SourceError> {
    let mut url = base_url()?
        .join(path)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let query = match url.query() {
        Some(existing) if !existing.is_empty() => format!("{existing}&_rsc"),
        _ => "_rsc".to_owned(),
    };
    url.set_query(Some(&query));
    Ok(url)
}

fn base_url() -> Result<Url, SourceError> {
    Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
}

fn slug_of(manga_url: &str) -> Result<String, SourceError> {
    let url = base_url()?
        .join(manga_url)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments()
        .and_then(|segments| {
            segments
                .collect::<Vec<_>>()
                .get(1)
                .map(|slug| (*slug).to_owned())
        })
        .ok_or_else(|| SourceError::Other(format!("no slug in {manga_url}")))
}

fn manga_page_url(manga: &SManga) -> Result<String, SourceError> {
    Ok(format!("{BASE_URL}/series/{}", slug_of(&manga.url)?))
}

fn chapter_page_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn page_for(index: usize, image: &str, chapter_url: &str) -> Result<Page, SourceError> {
    let mut url = Url::parse(image).map_err(|error| SourceError::Other(error.to_string()))?;
    url.set_fragment(Some(&format!("{index},{chapter_url}")));
    Ok(Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(url.to_string()),
        music_key: None,
    })
}

#[async_trait]
impl Source for Hayalistic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(filter_list(Some(genres.as_slice())));
        }
        let _preload = self.load_genres().await;
        Ok(filter_list(None))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(page, "popular", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(page, "updated", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let options = self.search_options(filters);
        let mut extra: Vec<(&str, String)> = Vec::new();
        if !query.is_empty() {
            extra.push(("search", query.to_owned()));
        }
        if let Some(genre) = options.genre {
            extra.push(("genre", genre));
        }
        if options.completed {
            extra.push(("collection", "completed".to_owned()));
        }
        let sort = options.sort.unwrap_or("popular");
        self.series_page(page, sort, &extra).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url)?;
        let manga = if fetch_details {
            let mut details = self.fetch_details(&slug).await?.to_smanga();
            details.initialized = true;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&slug).await?
        } else {
            chapters
        };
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
        let manga_link = manga.map(manga_page_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_page_url(chapter)))
            .collect();
        Ok((manga_link, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let images = self.fetch_images(&chapter.url).await?;
        images
            .iter()
            .enumerate()
            .map(|(index, image)| page_for(index, image, &chapter.url))
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let mut image = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        let reference = image.fragment().map(str::to_owned);
        image.set_fragment(None);
        let mut response = self.net.send(Request::get(image.as_str())).await?;
        if response.code == 403
            && let Some(reference) = reference.as_deref()
            && reference.contains(',')
        {
            response = self.refresh_image(reference).await?;
        }
        let fetched = response.success()?.into_fetched();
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
    fn api_urls_put_sort_before_search_and_page_last() {
        let query = vec![
            ("sort", "popular".to_owned()),
            ("search", "a b".to_owned()),
            ("page", "2".to_owned()),
        ];
        let url = api_url(&["series"], &query).expect("url");
        assert_eq!(
            url.as_str(),
            "https://hayalistic.online/api/series?sort=popular&search=a+b&page=2"
        );
    }

    #[test]
    fn rsc_urls_carry_a_bare_flag() {
        let url = rsc_url("/series/x/chapter/id-1").expect("url");
        assert_eq!(
            url.as_str(),
            "https://hayalistic.online/series/x/chapter/id-1?_rsc"
        );
    }

    #[test]
    fn slugs_come_from_the_second_path_segment() {
        assert_eq!(slug_of("/manga/abc/").expect("slug"), "abc");
        assert_eq!(slug_of("/series/abc").expect("slug"), "abc");
    }
}
