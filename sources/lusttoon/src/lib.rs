#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod flight;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use regex::Regex;
use scraper::Html;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{HomeDto, PagechesDto, SearchResponseDto, SerieDto};
use crate::filters::{
    GENRE_POSITION, GENRES, STATUS_POSITION, STATUSES, TYPE_POSITION, TYPES, filters, selected,
    sort_direction, sort_order, sort_selection,
};
use crate::flight::Flight;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lustoon.com";
const API_URL: &str = "https://back.lustoon.com";
const SOURCE_ID: i64 = 5_466_172_882_050_312_169;
const PAGE_SIZE: &str = "24";

const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

static IMAGE_URL_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?i)https?://media\.lustoon\.com/file/[^"\s']+\.(?:jpg|jpeg|png|webp|avif)"#).ok()
});

pub struct LustToon {
    info: SourceInfo,
    net: Net,
}

impl LustToon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LustToon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("LustToon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn rsc(&self, url: &str) -> Result<String, SourceError> {
        let request = Request::get(url).header("RSC", "1");
        Ok(self.net.send(request).await?.success()?.text())
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn search_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response: SearchResponseDto = self.json(url).await?;
        Ok(MangasPage {
            mangas: response.mangas(),
            has_next_page: response.has_next(),
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(host) = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned))
        else {
            return Ok(None);
        };
        if url.host_str() != Some(host.as_str()) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"comic") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/comic/{slug}"),
            ..SManga::default()
        };
        Ok(self
            .manga_update(manga, Vec::new(), true, false)
            .await
            .ok()
            .map(|update| update.manga))
    }
}

fn query_url(path: &str, pairs: &[(&str, String)]) -> Result<String, SourceError> {
    let mut url = Url::parse(API_URL)
        .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
    url.set_path(path);
    let query = pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", utf8_percent_encode(value, QUERY_ENCODE_SET)))
        .collect::<Vec<_>>()
        .join("&");
    url.set_query(Some(&query));
    Ok(url.to_string())
}

fn filter_params(
    page: i32,
    loading: bool,
    order: &str,
    direction: &str,
) -> Vec<(&'static str, String)> {
    let pairs = vec![
        ("page", page.to_string()),
        ("limit", PAGE_SIZE.to_owned()),
        ("orderBy", order.to_owned()),
        ("sort", direction.to_owned()),
        ("gendersId", String::new()),
        ("origin", String::new()),
        ("state", String::new()),
    ];
    if loading {
        let mut pairs = pairs;
        pairs.push(("loading", "true".to_owned()));
        return pairs;
    }
    pairs
}

fn search_params(page: i32, changes: &[FilterChange]) -> Vec<(&'static str, String)> {
    let selection = sort_selection(changes);
    vec![
        ("page", page.to_string()),
        ("limit", PAGE_SIZE.to_owned()),
        ("loading", "true".to_owned()),
        ("orderBy", sort_order(selection)),
        ("sort", sort_direction(selection).to_owned()),
        ("gendersId", selected(changes, GENRE_POSITION, &GENRES)),
        ("origin", selected(changes, TYPE_POSITION, &TYPES)),
        ("state", selected(changes, STATUS_POSITION, &STATUSES)),
    ]
}

fn object_to_dto<T: serde::de::DeserializeOwned>(
    found: Option<&Map<String, Value>>,
) -> Result<T, SourceError> {
    let map = found.ok_or_else(|| SourceError::Other("missing Next.js payload".to_owned()))?;
    serde_json::from_value(Value::Object(map.clone()))
        .map_err(|error| SourceError::Other(format!("json: {error}")))
}

#[async_trait]
impl Source for LustToon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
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
        self.search_page(&query_url(
            "/filtrar",
            &filter_params(page, true, "6", "desc"),
        )?)
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            let body = self.rsc(&format!("{BASE_URL}/")).await?;
            let flight = Flight::from_rsc(&body);
            let found = flight
                .find_object(&["comics"])
                .filter(|object| object.get("comics").is_some_and(Value::is_array));
            if let Ok(home) = object_to_dto::<HomeDto>(found) {
                let mangas = home.mangas();
                if !mangas.is_empty() {
                    return Ok(MangasPage {
                        mangas,
                        has_next_page: true,
                    });
                }
            }
        }
        self.search_page(&query_url(
            "/filtrar",
            &filter_params(page - 1, true, "3", "desc"),
        )?)
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let url = query_url("/home/buscar", &[("query", query.to_owned())])?;
            let items: Vec<crate::dto::SearchItemDto> = self.json(&url).await?;
            return Ok(MangasPage {
                mangas: items
                    .iter()
                    .filter(|item| item.slug.is_some())
                    .map(crate::dto::SearchItemDto::to_smanga)
                    .collect(),
                has_next_page: false,
            });
        }
        self.search_page(&query_url("/filtrar", &search_params(page, changes))?)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let body = self.rsc(&format!("{BASE_URL}{}", manga.url)).await?;
        let flight = Flight::from_rsc(&body);
        let found = flight
            .find_object(&["slug", "chapters"])
            .ok_or_else(|| SourceError::Other("Failed to find valid series data".to_owned()))?;
        let serie: SerieDto = serde_json::from_value(Value::Object(found.clone()))
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let slug = serie
            .slug
            .clone()
            .unwrap_or_else(|| manga.url.rsplit('/').next().unwrap_or_default().to_owned());
        Ok(MangaUpdate {
            manga: serie.to_smanga(),
            chapters: serie.chapters(&slug),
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let body = response.text();
        let doc = Html::parse_document(&body);
        let flight = Flight::from_document(&doc);
        let pageches: PagechesDto = object_to_dto(flight.find_object(&["urlImg", "chapterId"]))?;
        let mut images = pageches
            .url_img
            .as_deref()
            .and_then(|url_img| serde_json::from_str::<Vec<String>>(url_img).ok())
            .unwrap_or_default();
        if images.is_empty() {
            images = IMAGE_URL_RE.as_ref().map_or_else(Vec::new, |regex| {
                regex
                    .find_iter(&body)
                    .map(|found| found.as_str().to_owned())
                    .filter(|url| url.contains("/serie/"))
                    .collect()
            });
        }
        let mut seen: Vec<String> = Vec::new();
        let mut pages = Vec::new();
        for image in images {
            let image = image.replace("http://", "https://");
            if image.contains("brakeout") || seen.contains(&image) {
                continue;
            }
            seen.push(image.clone());
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
            });
        }
        Ok(pages)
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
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
    fn filter_urls_keep_the_kotlin_parameter_order() {
        let url = query_url("/filtrar", &filter_params(1, true, "6", "desc")).unwrap();
        assert_eq!(
            url,
            "https://back.lustoon.com/filtrar?page=1&limit=24&orderBy=6&sort=desc&gendersId=&origin=&state=&loading=true"
        );
    }

    #[test]
    fn search_urls_put_loading_before_the_sort() {
        let url = query_url("/filtrar", &search_params(2, &[])).unwrap();
        assert_eq!(
            url,
            "https://back.lustoon.com/filtrar?page=2&limit=24&loading=true&orderBy=3&sort=desc&gendersId=&origin=&state="
        );
    }

    #[test]
    fn search_urls_carry_the_selected_filters() {
        let changes = vec![
            FilterChange {
                position: TYPE_POSITION,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: STATUS_POSITION,
                select_state: Some(4),
                ..FilterChange::default()
            },
            FilterChange {
                position: GENRE_POSITION,
                select_state: Some(32),
                ..FilterChange::default()
            },
            FilterChange {
                position: 0,
                sort_state: Some(ext_common::api::SortSelection {
                    index: 4,
                    ascending: true,
                }),
                ..FilterChange::default()
            },
        ];
        let url = query_url("/filtrar", &search_params(1, &changes)).unwrap();
        assert_eq!(
            url,
            "https://back.lustoon.com/filtrar?page=1&limit=24&loading=true&orderBy=5&sort=asc&gendersId=32&origin=2&state=4"
        );
    }

    #[test]
    fn image_urls_are_https_deduplicated_and_skip_breakout_assets() {
        let body = concat!(
            "http://media.lustoon.com/file/x/serie/a/00.jpg ",
            "http://media.lustoon.com/file/x/serie/a/00.jpg ",
            "http://media.lustoon.com/file/x/serie/brakeout/01.jpg ",
            "https://media.lustoon.com/file/x/serie/a/02.webp"
        );
        let regex = IMAGE_URL_RE.as_ref().unwrap();
        let images: Vec<String> = regex
            .find_iter(body)
            .map(|found| found.as_str().replace("http://", "https://"))
            .filter(|url| url.contains("/serie/") && !url.contains("brakeout"))
            .collect();
        let mut unique: Vec<String> = Vec::new();
        for image in images {
            if !unique.contains(&image) {
                unique.push(image);
            }
        }
        assert_eq!(
            unique,
            vec![
                "https://media.lustoon.com/file/x/serie/a/00.jpg".to_owned(),
                "https://media.lustoon.com/file/x/serie/a/02.webp".to_owned()
            ]
        );
    }
}
