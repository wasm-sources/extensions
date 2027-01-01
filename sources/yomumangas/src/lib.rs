mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::dto::{
    ChaptersResponse, FilterData, LatestUpdatesResponse, MangaDetailsResponse, MangaDto,
    SearchMangaDto, SearchResponse,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://yomumangas.com";
const API_URL: &str = "https://api.yomumangas.com";
const PAGE_PATTERN: &str = r#"b2://chapters/[^"\\]+"#;
const NO_PAGES_ERROR: &str = "Nenhuma página encontrada. O layout do site pode ter mudado.";

pub struct Yomumangas {
    info: SourceInfo,
    net: Net,
    filter_data: Mutex<Option<FilterData>>,
}

impl Yomumangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_636_954_121_036_022_614,
                name: "Yomu Mangás".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Yomu Mangás ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_filter_data(&self) -> Result<(), SourceError> {
        let tags: FilterData = self.get_json(format!("{API_URL}/tags")).await?;
        let genres: FilterData = self.get_json(format!("{API_URL}/genres")).await?;
        let mut data = FilterData {
            tags: tags.tags,
            genres: genres.genres,
        };
        data.tags.sort_by(|a, b| a.name.cmp(&b.name));
        data.genres.sort_by(|a, b| a.name.cmp(&b.name));
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data);
        }
        Ok(())
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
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

fn split_manga_url(url: &str) -> (&str, &str) {
    url.split_once('#').unwrap_or((url, ""))
}

fn search_url(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    data: Option<&FilterData>,
) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("page", &page.to_string());
    if !query.is_empty() {
        serializer.append_pair("q", query);
    }
    let selections = [
        (
            "type",
            filters::selected_part(changes, filters::TYPE_POSITION, filters::TYPE_OPTIONS),
        ),
        (
            "status",
            filters::selected_part(changes, filters::STATUS_POSITION, filters::STATUS_OPTIONS),
        ),
        (
            "nsfw",
            filters::selected_part(changes, filters::NSFW_POSITION, filters::NSFW_OPTIONS),
        ),
    ];
    for (key, value) in selections {
        if !value.is_empty() {
            serializer.append_pair(key, value);
        }
    }
    if let Some(data) = data {
        let (genres, tags) = filters::selected_ids(changes, data);
        if let Some(genres) = genres {
            serializer.append_pair("genres", &genres);
        }
        if let Some(tags) = tags {
            serializer.append_pair("tags", &tags);
        }
    }
    format!("{API_URL}/search/medias?{}", serializer.finish())
}

fn manga_page_url(id: &str, slug: &str) -> String {
    format!("{BASE_URL}/mangas/{id}/{slug}")
}

fn page_list_from_html(html: &str) -> Result<Vec<Page>, SourceError> {
    let regex = Regex::new(PAGE_PATTERN).map_err(|error| SourceError::Other(error.to_string()))?;
    let pages: Vec<Page> = regex
        .find_iter(html)
        .enumerate()
        .map(|(index, found)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(dto::replace_b2_uri(found.as_str())),
            music_key: None,
        })
        .collect();
    if pages.is_empty() {
        return Err(SourceError::Other(NO_PAGES_ERROR.to_owned()));
    }
    Ok(pages)
}

#[async_trait]
impl Source for Yomumangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(data) = self.cached_filter_data() {
            return Ok(filters::build(Some(&data)));
        }
        let _preload = self.load_filter_data().await;
        Ok(filters::build(None))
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
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let response: LatestUpdatesResponse = self
            .get_json(format!("{API_URL}/home/updates?page={page}"))
            .await?;
        Ok(MangasPage {
            mangas: response.medias.iter().map(MangaDto::to_manga).collect(),
            has_next_page: page < 20,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let data = self.cached_filter_data();
        let url = search_url(page, query, filters, data.as_ref());
        let response: SearchResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: response
                .mangas
                .iter()
                .map(SearchMangaDto::to_manga)
                .collect(),
            has_next_page: page < response.pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (id, slug) = split_manga_url(&manga.url);
        let (id, slug) = (id.to_owned(), slug.to_owned());
        let details = if fetch_details {
            let response: MangaDetailsResponse =
                self.get_json(format!("{API_URL}/mangas/{id}")).await?;
            response.manga.to_manga()
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let response: ChaptersResponse = self
                .get_json(format!("{API_URL}/mangas/{id}/chapters"))
                .await?;
            response
                .chapters
                .iter()
                .map(|chapter| chapter.to_chapter(&id, &slug))
                .rev()
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.and_then(|manga| {
            let (id, slug) = manga.url.split_once('#')?;
            Some(manga_page_url(id, slug))
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let html = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?
            .text();
        page_list_from_html(&html)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn search_url_puts_page_first_and_skips_empty_filters() {
        assert_eq!(
            search_url(2, "love", &[], None),
            "https://api.yomumangas.com/search/medias?page=2&q=love"
        );
        assert_eq!(
            search_url(1, "", &[], None),
            "https://api.yomumangas.com/search/medias?page=1"
        );
    }

    #[test]
    fn manga_urls_split_on_the_hash() {
        assert_eq!(split_manga_url("12#slug"), ("12", "slug"));
        assert_eq!(split_manga_url("12"), ("12", ""));
        assert_eq!(
            manga_page_url("12", "slug"),
            "https://yomumangas.com/mangas/12/slug"
        );
    }

    #[test]
    fn page_list_rewrites_b2_links_and_rejects_empty_pages() {
        let html = r#"<img src="b2://chapters/one.webp"><img src="b2://chapters/two.webp">"#;
        let pages = page_list_from_html(html).unwrap_or_default();
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://b2.yomumangas.com/chapters/two.webp")
        );
        assert!(page_list_from_html("<html></html>").is_err());
    }
}
