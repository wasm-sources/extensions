#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod markdown;
mod nextjs;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BrowseDto, ChapterPageDto, MangaPageDto, SearchDto};
use crate::nextjs::extract;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.asuratoons.info";
const SOURCE_ID: i64 = 1_355_417_827_809_951_744;
const SORT_LABELS: &[(&str, &str)] = &[
    ("Most popular", "popular"),
    ("Latest updated", "latest"),
    ("Newest added", "newest"),
    ("Highest rated", "rating"),
    ("A to Z", "alphabetical"),
    ("Most chapters", "chapters"),
];
const STATUS_LABELS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Cancelled", "cancelled"),
];
const GENRE_NAMES: &[&str] = &[
    "Action",
    "Adventure",
    "Boys' Love",
    "Comedy",
    "Drama",
    "Erotica",
    "Fantasy",
    "Girls' Love",
    "Harem",
    "Historical",
    "Horror",
    "Mystery",
    "Office Workers",
    "Psychological",
    "Raw",
    "Romance",
    "School Life",
    "Sports",
    "Supernatural",
    "Thriller",
];

pub struct Asuratoons {
    info: SourceInfo,
    net: Net,
}

impl Asuratoons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Asuratoons (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Asuratoons (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn segment_url(path: &str, segment: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/{path}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid url".to_owned()))?
            .push(segment);
        Ok(url.into())
    }

    async fn get_rsc<T, F>(&self, url: &str, predicate: F) -> Result<T, SourceError>
    where
        T: serde::de::DeserializeOwned,
        F: Fn(&Map<String, Value>) -> bool + Copy,
    {
        let response = self
            .net
            .send(Request::get(url).header("RSC", "1"))
            .await?
            .success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        extract(&content_type, &response.body, predicate)
    }

    async fn get_browse(
        &self,
        page: i32,
        sort: &str,
        status: &str,
        genre: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!(
            "{BASE_URL}/browse?page={page}&sort={}",
            encode_component(sort)
        );
        if !status.is_empty() {
            url.push_str("&status=");
            url.push_str(&encode_component(status));
        }
        if !genre.is_empty() {
            url.push_str("&genre=");
            url.push_str(&encode_component(genre));
        }
        let result: BrowseDto = self.get_rsc(&url, is_browse).await?;
        Ok(MangasPage {
            mangas: result
                .manga
                .iter()
                .map(crate::dto::MangaDto::to_smanga)
                .collect(),
            has_next_page: result.has_next_page(),
        })
    }

    async fn search_page(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/search?q={}&page={page}",
            encode_component(query.trim())
        );
        let result: SearchDto = self.get_rsc(&url, is_search).await?;
        Ok(MangasPage {
            mangas: result
                .manga
                .iter()
                .map(crate::dto::MangaDto::to_smanga)
                .collect(),
            has_next_page: result.has_next_page(),
        })
    }

    async fn get_manga_page(&self, slug: &str) -> Result<MangaPageDto, SourceError> {
        let url = Self::segment_url("manga", slug)?;
        self.get_rsc(&url, is_manga_page).await
    }

    async fn get_chapter_page(&self, slug: &str) -> Result<ChapterPageDto, SourceError> {
        let url = Self::segment_url("chapter", slug)?;
        self.get_rsc(&url, is_chapter_page).await
    }
}

fn is_browse(map: &Map<String, Value>) -> bool {
    map.contains_key("manga") && map.contains_key("currentPage") && map.contains_key("totalPages")
}

fn is_search(map: &Map<String, Value>) -> bool {
    map.contains_key("manga") && map.contains_key("page") && map.contains_key("totalPages")
}

fn is_manga_page(map: &Map<String, Value>) -> bool {
    map.get("manga")
        .and_then(Value::as_object)
        .is_some_and(|manga| manga.contains_key("chapters"))
}

fn is_chapter_page(map: &Map<String, Value>) -> bool {
    map.contains_key("chapter") && map.contains_key("manga")
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn filter_list() -> Vec<Filter> {
    let mut genre_values = vec!["All".to_owned()];
    genre_values.extend(GENRE_NAMES.iter().map(|name| (*name).to_owned()));
    vec![
        Filter::Header {
            name: "Filters are ignored with a text search".to_owned(),
        },
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS_LABELS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Genre".to_owned(),
            values: genre_values,
            default: 0,
        },
    ]
}

fn select_value(changes: &[FilterChange], position: i32, options: &[&str]) -> Option<String> {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())?;
    options.get(index).map(|value| (*value).to_owned())
}

fn genre_value(changes: &[FilterChange]) -> Option<String> {
    let index = changes
        .iter()
        .find(|change| change.position == 3)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())?;
    if index == 0 {
        return Some(String::new());
    }
    GENRE_NAMES.get(index - 1).map(|name| (*name).to_owned())
}

#[async_trait]
impl Source for Asuratoons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        self.get_browse(page, "popular", "", "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_browse(page, "latest", "", "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let sort =
                select_value(filters, 1, &sort_values()).unwrap_or_else(|| "popular".to_owned());
            let status = select_value(filters, 2, &status_values()).unwrap_or_default();
            let genre = genre_value(filters).unwrap_or_default();
            return self.get_browse(page, &sort, &status, &genre).await;
        }
        self.search_page(page, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let page = self.get_manga_page(&manga.url).await?;
        Ok(MangaUpdate {
            manga: page.manga.to_smanga(),
            chapters: page
                .manga
                .chapters
                .iter()
                .map(crate::dto::ChapterDto::to_schapter)
                .collect(),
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter.url.rsplit('/').next().unwrap_or_default();
        let page = self.get_chapter_page(slug).await?;
        Ok(page
            .chapter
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
            .filter(|url| !url.is_empty())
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

fn sort_values() -> Vec<&'static str> {
    SORT_LABELS.iter().map(|(_, value)| *value).collect()
}

fn status_values() -> Vec<&'static str> {
    STATUS_LABELS.iter().map(|(_, value)| *value).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, index: i64) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(i32::try_from(index).unwrap_or_default()),
            ..FilterChange::default()
        }
    }

    #[test]
    fn browse_urls_follow_the_original_order() {
        assert_eq!(
            format!(
                "{BASE_URL}/browse?page=1&sort={}",
                encode_component("popular")
            ),
            "https://www.asuratoons.info/browse?page=1&sort=popular"
        );
    }

    #[test]
    fn search_urls_trim_the_query() {
        assert_eq!(
            format!(
                "{BASE_URL}/search?q={}&page=2",
                encode_component(" love ".trim())
            ),
            "https://www.asuratoons.info/search?q=love&page=2"
        );
    }

    #[test]
    fn select_values_read_the_filter_changes() {
        assert_eq!(
            select_value(&[select(1, 3)], 1, &sort_values()),
            Some("rating".to_owned())
        );
        assert_eq!(select_value(&[], 1, &sort_values()), None);
        assert_eq!(
            select_value(&[select(2, 2)], 2, &status_values()),
            Some("Completed".to_owned())
        );
    }

    #[test]
    fn genre_values_skip_the_all_option() {
        assert_eq!(genre_value(&[select(3, 0)]), Some(String::new()));
        assert_eq!(genre_value(&[select(3, 1)]), Some("Action".to_owned()));
        assert_eq!(genre_value(&[]), None);
    }

    #[test]
    fn segment_urls_percent_encode_the_segment() -> Result<(), SourceError> {
        assert_eq!(
            Asuratoons::segment_url("manga", "all-or-nothing")?,
            "https://www.asuratoons.info/manga/all-or-nothing"
        );
        assert_eq!(
            Asuratoons::segment_url("manga", "/zzzz-missing")?,
            "https://www.asuratoons.info/manga/%2Fzzzz-missing"
        );
        Ok(())
    }

    #[test]
    fn predicates_match_the_dto_shapes() {
        let browse = serde_json::json!({"manga": [], "currentPage": 1, "totalPages": 2});
        assert!(browse.as_object().is_some_and(is_browse));
        let search = serde_json::json!({"manga": [], "page": 1, "totalPages": 2});
        assert!(search.as_object().is_some_and(is_search));
        let details = serde_json::json!({"manga": {"chapters": []}});
        assert!(details.as_object().is_some_and(is_manga_page));
        let chapter = serde_json::json!({"chapter": {}, "manga": {}});
        assert!(chapter.as_object().is_some_and(is_chapter_page));
    }
}
