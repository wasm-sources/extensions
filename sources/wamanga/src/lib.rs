mod date;
mod dto;
mod filters;
mod svelte;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{Catalog, Details, FileEntry, MangaDetails, Pages, RelatedManga, related_memo};
use crate::filters::{PEGI_RATINGS, STATUSES, TRANSLATION_STATUSES, TYPES};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://wamanga.ru";
const SOURCE_ID: i64 = 1_686_869_715_645_322_994;
const PAGE_SIZE: i32 = 24;
const SVELTE_DATA_SUFFIX: &str = "__data.json?x-sveltekit-invalidated=001";

pub struct WaManga {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl WaManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "WaManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("WaManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_json(&self, url: String) -> Result<Value, SourceError> {
        let response: Response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        svelte::decode_body(&response.text())
    }

    fn catalog_url(page: i32, sort_key: &str, descending: bool) -> String {
        let mut params = vec![
            ("offset", ((page - 1) * PAGE_SIZE).to_string()),
            ("limit", PAGE_SIZE.to_string()),
            ("x-sveltekit-invalidated", "001".to_owned()),
        ];
        params.push(("sortKey", sort_key.to_owned()));
        params.push(("sortDescending", descending.to_string()));
        format!("{BASE_URL}/catalog/__data.json?{}", encode_params(&params))
    }

    fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
        let mut params = vec![
            ("offset", ((page - 1) * PAGE_SIZE).to_string()),
            ("limit", PAGE_SIZE.to_string()),
            ("x-sveltekit-invalidated", "001".to_owned()),
        ];
        if !query.trim().is_empty() {
            params.push(("query", query.trim().to_owned()));
        }
        let sort = filters::sort(changes);
        let sort_key = filters::SORT_ENTRIES
            .get(sort.index)
            .map_or("updatedAt", |(_, key)| *key);
        params.push(("sortKey", sort_key.to_owned()));
        params.push(("sortDescending", sort.descending.to_string()));
        for (name, values) in [
            ("types", filters::checked(changes, 1, &TYPES)),
            ("statuses", filters::checked(changes, 2, &STATUSES)),
            (
                "translationStatuses",
                filters::checked(changes, 3, &TRANSLATION_STATUSES),
            ),
            ("pegiRatings", filters::checked(changes, 4, &PEGI_RATINGS)),
        ] {
            for value in values {
                params.push((name, value.to_owned()));
            }
        }
        if let Some(value) = filters::year(changes, 5, 0) {
            params.push(("releaseYearFrom", value));
        }
        if let Some(value) = filters::year(changes, 5, 1) {
            params.push(("releaseYearTo", value));
        }
        format!("{BASE_URL}/catalog/__data.json?{}", encode_params(&params))
    }

    fn parse_catalog(value: &Value) -> Result<MangasPage, SourceError> {
        let catalog: Catalog = serde_json::from_value(value.clone())
            .map_err(|error| SourceError::Other(format!("invalid catalog: {error}")))?;
        let mangas: Vec<SManga> = catalog
            .initial_mangas
            .iter()
            .map(|item| item.to_smanga(BASE_URL))
            .collect();
        let has_next_page = i32::try_from(mangas.len()).unwrap_or(i32::MAX) >= PAGE_SIZE;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn parse_details(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/{}/{SVELTE_DATA_SUFFIX}",
                manga.url
            )))
            .await?
            .success()?;
        let body = response.text();
        let value = svelte::decode_body(&body)?;
        let details: Details = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid details: {error}")))?;
        let related = resolve_related(&details, &body);
        let mut updated = details.manga.to_smanga(BASE_URL);
        if let Some(related) = related {
            updated.memo = related_memo(&related);
        }
        let chapters = details
            .manga
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&details.manga.manga_url()))
            .collect();
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn page_files(&self, chapter: &SChapter) -> Result<Vec<FileEntry>, SourceError> {
        let (kind, slug, position) = split_chapter_url(&chapter.url)?;
        let value = self
            .get_json(format!(
                "{BASE_URL}/{kind}/{slug}/glava-{position}/{SVELTE_DATA_SUFFIX}"
            ))
            .await?;
        let pages: Pages = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid pages: {error}")))?;
        let mut files = pages.chapter.files;
        files.sort_by(|left, right| left.order().total_cmp(&right.order()));
        Ok(files)
    }
}

fn encode_params(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode_component(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn split_chapter_url(url: &str) -> Result<(&str, &str, &str), SourceError> {
    let parts: Vec<&str> = url.splitn(3, '/').collect();
    match parts.as_slice() {
        [kind, slug, position] => Ok((kind, slug, position)),
        _ => Err(SourceError::Other(format!(
            "Invalid chapter URL format: {url}"
        ))),
    }
}

fn resolve_related(details: &Details, body: &str) -> Option<Vec<SManga>> {
    let inline = inline_related(details)?;
    if !inline.is_empty() {
        return Some(inline);
    }
    let promise_id = related_promise_id(details);
    let Some(promise_id) = promise_id else {
        return Some(Vec::new());
    };
    let chunk = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .skip(1)
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|chunk| chunk.get("id").and_then(Value::as_i64) == Some(i64::from(promise_id)))?;
    let decoded = svelte::decode_pool(chunk.get("data")?).ok()?;
    let related: Vec<MangaDetails> = serde_json::from_value(decoded).ok()?;
    Some(
        related
            .iter()
            .map(|manga| manga.to_smanga(BASE_URL))
            .collect(),
    )
}

fn inline_related(details: &Details) -> Option<Vec<SManga>> {
    let Some(same) = details.same_mangas.as_ref() else {
        return Some(Vec::new());
    };
    if same.is_null() || related_promise_id(details).is_some() {
        return Some(Vec::new());
    }
    let related: Vec<RelatedManga> = serde_json::from_value(same.clone()).ok()?;
    Some(related.iter().map(RelatedManga::to_smanga).collect())
}

fn related_promise_id(details: &Details) -> Option<i32> {
    let array = details.same_mangas.as_ref()?.as_array()?;
    if array.len() != 2 {
        return None;
    }
    if array.first()?.as_str() != Some("Promise") {
        return None;
    }
    let id = match array.get(1)? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    };
    id.and_then(|id| i32::try_from(id).ok())
}

#[async_trait]
impl Source for WaManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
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
        let value = self
            .get_json(Self::catalog_url(page, "likes", true))
            .await?;
        Self::parse_catalog(&value)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let value = self
            .get_json(Self::catalog_url(page, "updatedAt", true))
            .await?;
        Self::parse_catalog(&value)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let value = self
            .get_json(Self::search_url(page, query, changes))
            .await?;
        Self::parse_catalog(&value)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.parse_details(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                split_chapter_url(&chapter.url).map(|(kind, slug, position)| {
                    Some(format!("{BASE_URL}/{kind}/{slug}/glava-{position}"))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let files = self.page_files(chapter).await?;
        Ok(files
            .iter()
            .enumerate()
            .map(|(index, file)| file.to_page(i32::try_from(index).unwrap_or(i32::MAX), BASE_URL))
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
    fn splits_chapter_urls_into_type_slug_and_position() {
        assert_eq!(
            split_chapter_url("manhwa/snoshenie-elfov/80").ok(),
            Some(("manhwa", "snoshenie-elfov", "80"))
        );
        assert!(split_chapter_url("manhwa/snoshenie-elfov").is_err());
    }

    #[test]
    fn builds_catalog_urls_in_the_original_order() {
        assert_eq!(
            WaManga::catalog_url(2, "likes", true),
            "https://wamanga.ru/catalog/__data.json?offset=24&limit=24&x-sveltekit-invalidated=001&sortKey=likes&sortDescending=true"
        );
    }

    #[test]
    fn builds_search_urls_with_sort_and_groups() {
        let check = |position: i32, child: i32| FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: child,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let text = FilterChange {
            position: 5,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                text_state: Some("2020".to_owned()),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let url = WaManga::search_url(1, " love ", &[check(1, 0), check(4, 1), text]);
        assert_eq!(
            url,
            "https://wamanga.ru/catalog/__data.json?offset=0&limit=24&x-sveltekit-invalidated=001&query=love&sortKey=updatedAt&sortDescending=true&types=manga&pegiRatings=6%2B&releaseYearFrom=2020"
        );
    }
}
