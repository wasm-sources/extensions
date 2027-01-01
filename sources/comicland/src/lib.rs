#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comicland.org";
const API_URL: &str = "https://api.comicland.org/api";
const SOURCE_ID: i64 = 6_347_123_306_532_384_776;

const CATEGORIES: &[&str] = &["Recommended", "Official", "Ongoing", "Popular"];
const PAGE_SIZE: i32 = 20;

#[derive(Deserialize)]
struct ApiResponse<T> {
    data: Option<T>,
}

#[derive(Deserialize)]
struct PageData {
    #[serde(default)]
    list: Option<Vec<ComicDto>>,
    #[serde(default)]
    items: Option<Vec<ComicDto>>,
    #[serde(default, rename = "has_more")]
    has_more: Option<bool>,
}

impl PageData {
    fn comics(&self) -> &[ComicDto] {
        self.list
            .as_deref()
            .or(self.items.as_deref())
            .unwrap_or_default()
    }

    fn has_next_page(&self) -> bool {
        self.has_more
            .unwrap_or_else(|| self.comics().len() == usize::try_from(PAGE_SIZE).unwrap_or(20))
    }
}

#[derive(Deserialize)]
struct ComicDto {
    slug: String,
    title: String,
    #[serde(rename = "cover_url")]
    cover_url: String,
}

impl ComicDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover_url.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ComicDetailDto {
    slug: String,
    title: String,
    #[serde(rename = "cover_url")]
    cover_url: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    authors: Option<Vec<NameDto>>,
    #[serde(default)]
    artists: Option<Vec<NameDto>>,
    #[serde(default)]
    genres: Option<Vec<NameDto>>,
    #[serde(default)]
    chapters: Option<Vec<ChapterDto>>,
}

impl ComicDetailDto {
    fn into_smanga(self) -> SManga {
        let join_names = |names: Option<Vec<NameDto>>| {
            names.map(|names| {
                names
                    .into_iter()
                    .map(|name| name.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
        };
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: Some(self.cover_url),
            description: self.description,
            author: join_names(self.authors),
            artist: join_names(self.artists),
            genre: join_names(self.genres),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct NameDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(rename = "chapter_index")]
    chapter_index: f32,
    title: String,
}

impl ChapterDto {
    fn to_schapter(&self, slug: &str) -> SChapter {
        let index = format_index(self.chapter_index);
        SChapter {
            url: format!("/comic/{slug}/chapter/{index}"),
            name: self.title.clone(),
            chapter_number: self.chapter_index,
            scanlator: None,
            date_upload: 0,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct PagesData {
    #[serde(default)]
    pages: Vec<String>,
}

pub struct ComicLand {
    info: SourceInfo,
    net: Net,
}

impl ComicLand {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ComicLand".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ComicLand ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        url: &str,
    ) -> Result<ApiResponse<T>, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json from {url}: {error}")))
    }

    async fn manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response: ApiResponse<PageData> = self.get_json(url).await?;
        let Some(data) = response.data else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        let has_next_page = data.has_next_page();
        Ok(MangasPage {
            mangas: data.comics().iter().map(ComicDto::to_smanga).collect(),
            has_next_page,
        })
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

#[async_trait]
impl Source for ComicLand {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search ignores Category filter".to_owned(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES.iter().map(|name| (*name).to_owned()).collect(),
                default: 3,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = offset_of(page);
        self.manga_list(&format!(
            "{API_URL}/comics/popular?offset={offset}&limit={PAGE_SIZE}"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = offset_of(page);
        self.manga_list(&format!(
            "{API_URL}/comics?offset={offset}&limit={PAGE_SIZE}&status=ongoing"
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let offset = offset_of(page);
        if !query.trim().is_empty() {
            let mut url = parse_url(&format!("{API_URL}/comic/search"))?;
            url.query_pairs_mut()
                .append_pair("q", query)
                .append_pair("offset", &offset.to_string())
                .append_pair("limit", &PAGE_SIZE.to_string());
            return self.manga_list(url.as_str()).await;
        }
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .unwrap_or(3);
        let (endpoint, status) = category_endpoint(state);
        let mut url = parse_url(&format!("{API_URL}{endpoint}"))?;
        url.query_pairs_mut()
            .append_pair("offset", &offset.to_string())
            .append_pair("limit", &PAGE_SIZE.to_string());
        if let Some(status) = status {
            url.query_pairs_mut().append_pair("status", status);
        }
        self.manga_list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response: ApiResponse<ComicDetailDto> = self
            .get_json(&format!("{API_URL}/comic/detail?slug={}", manga.url))
            .await?;
        let data = response
            .data
            .ok_or_else(|| SourceError::Other("Failed to parse manga details".to_owned()))?;
        let chapters = data.chapters.as_ref().map_or_default(|chapters| {
            chapters
                .iter()
                .rev()
                .map(|chapter| chapter.to_schapter(&data.slug))
                .collect()
        });
        Ok(MangaUpdate {
            manga: data.into_smanga(),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/comic/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, index) = split_chapter_url(&chapter.url);
        let response: ApiResponse<PagesData> = self
            .get_json(&format!(
                "{API_URL}/chapter/pages_by_index?slug={slug}&index={index}"
            ))
            .await?;
        let pages = response.data.map_or_else(Vec::new, |data| data.pages);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
}

fn offset_of(page: i32) -> i32 {
    page.saturating_sub(1).saturating_mul(PAGE_SIZE)
}

fn category_endpoint(state: i32) -> (&'static str, Option<&'static str>) {
    match state {
        1 => ("/comics/official", None),
        3 => ("/comics/popular", None),
        2 => ("/comics", Some("ongoing")),
        _ => ("/comics", None),
    }
}

fn format_index(index: f32) -> String {
    let formatted = index.to_string();
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

fn split_chapter_url(url: &str) -> (&str, &str) {
    let after_comic = url.split_once("/comic/").map_or(url, |(_, rest)| rest);
    let (slug, index) = after_comic
        .split_once("/chapter/")
        .map_or((after_comic, ""), |(slug, index)| (slug, index));
    (slug, index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_offsets_are_twenty_per_page() {
        assert_eq!(offset_of(1), 0);
        assert_eq!(offset_of(2), 20);
        assert_eq!(offset_of(3), 40);
    }

    #[test]
    fn chapter_url_parts_are_split() {
        assert_eq!(
            split_chapter_url("/comic/someone-stop-her-uncensored/chapter/84"),
            ("someone-stop-her-uncensored", "84")
        );
        assert_eq!(split_chapter_url("slug"), ("slug", ""));
    }

    #[test]
    fn whole_chapter_indexes_drop_the_decimal_suffix() {
        assert_eq!(format_index(84.0), "84");
        assert_eq!(format_index(1.5), "1.5");
        assert_eq!(format_index(0.0), "0");
    }

    #[test]
    fn category_states_select_endpoints_and_status() {
        assert_eq!(category_endpoint(0), ("/comics", None));
        assert_eq!(category_endpoint(1), ("/comics/official", None));
        assert_eq!(category_endpoint(2), ("/comics", Some("ongoing")));
        assert_eq!(category_endpoint(3), ("/comics/popular", None));
        assert_eq!(category_endpoint(9), ("/comics", None));
    }
}
