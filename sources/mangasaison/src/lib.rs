#[cfg(target_arch = "wasm32")]
mod wasm;

mod crypto;
mod dto;
mod queries;
mod zip;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

use crate::crypto::resolve_image_key;
use crate::dto::{
    AccessResponse, DetailsResponse, GraphQlEnvelope, LatestResponse, MdPackage, RankingResponse,
    SearchResponse, ViewerResponse, content_to_chapter, hit_to_manga, parse_json, ranking_to_manga,
    title_to_manga,
};
use crate::queries::{
    DETAILS_QUERY, LATEST_QUERY, POPULAR_QUERY, SEARCH_ATTRIBUTES, SEARCH_RETURNED,
};
use crate::zip::{Entry, MAX_EOCD_SEARCH, entry_payload, entry_range, locate, parse_entries};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mechacomi.jp";
const ALGOLIA_URL: &str = "https://l66va7452h-dsn.algolia.net/1/indexes/cominavi/query";
const ALGOLIA_APP_ID: &str = "L66VA7452H";
const ALGOLIA_API_KEY: &str = "dfe863b14fd0035402b32fa3bc00d27c";
const PAGE_LIMIT: i32 = 30;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const PACKAGE_ENTRY: &str = "META-INF/package.json";

pub struct Mangasaison {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn json_array(values: &[&str]) -> String {
    values
        .iter()
        .map(|value| json_string(value))
        .collect::<Vec<_>>()
        .join(",")
}

fn graphql_body(operation: &str, query: &str, variables: &str) -> String {
    format!(
        "{{\"operationName\":{},\"query\":{},\"variables\":{variables}}}",
        json_string(operation),
        json_string(query)
    )
}

fn search_body(query: &str, page: i32) -> String {
    format!(
        "{{\"query\":{},\"page\":{},\"hitsPerPage\":36,\"filters\":{},\"attributesToRetrieve\":[{}],\"attributesToHighlight\":[],\"restrictSearchableAttributes\":[{}]}}",
        json_string(query),
        page.saturating_sub(1),
        json_string("isSearchable=1 AND isValid=1 AND payTitleId=-1"),
        json_array(SEARCH_RETURNED),
        json_array(SEARCH_ATTRIBUTES)
    )
}

fn parse_tokyo_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").map_or(0, |naive| {
        FixedOffset::east_opt(9 * 3600).map_or(0, |zone| {
            zone.from_local_datetime(&naive)
                .single()
                .map_or(0, |local| local.timestamp_millis())
        })
    })
}

fn io_error() -> SourceError {
    SourceError::Io {
        host_unreachable: false,
    }
}

fn partial(response: Response) -> Result<Response, SourceError> {
    if response.code == 206 {
        Ok(response)
    } else {
        Err(io_error())
    }
}

fn header_value<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn parse_graphql<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, SourceError> {
    let envelope: GraphQlEnvelope<T> = parse_json(body)?;
    if !envelope.errors.is_empty() {
        let message = envelope
            .errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(SourceError::Other(message));
    }
    envelope.data.ok_or_else(|| {
        SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
    })
}

impl Mangasaison {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_468_001_507_218_227_155,
                name: "Manga Saison".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Manga Saison ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    fn api_url() -> String {
        format!("{BASE_URL}/api/query")
    }

    fn viewer_url() -> String {
        format!("{BASE_URL}/api/v1/mdviewer")
    }

    fn is_hidden_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hidden_locked()),
            default: false,
        }]
    }

    async fn post_json<T: for<'de> Deserialize<'de>>(
        &self,
        request: Request,
    ) -> Result<T, SourceError> {
        let response = self.net.send(request).await?.success()?;
        parse_json(&response.body)
    }

    async fn popular_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let limit = page.saturating_mul(PAGE_LIMIT);
        let variables = format!("{{\"genreIds\":[\"overall\"],\"limit\":{limit}}}");
        let body = graphql_body("storeLatestWeeklySalesRankings", POPULAR_QUERY, &variables);
        let response: RankingResponse =
            parse_graphql(&self.post_body(Self::api_url(), body).await?.body)?;
        let result: Vec<_> = response
            .rankings
            .iter()
            .flat_map(|ranking| ranking.ranking.iter())
            .collect();
        let skip = usize::try_from(page.saturating_sub(1).saturating_mul(PAGE_LIMIT))
            .unwrap_or(usize::MAX);
        let mangas = result
            .iter()
            .skip(skip)
            .map(|ranking| ranking_to_manga(ranking))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: result.len() == usize::try_from(limit).unwrap_or(usize::MAX),
        })
    }

    async fn latest_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = page.saturating_sub(1).saturating_mul(PAGE_LIMIT);
        let variables =
            format!("{{\"layoutId\":\"general\",\"limit\":{PAGE_LIMIT},\"offset\":{offset}}}");
        let body = graphql_body("newArrivalContents", LATEST_QUERY, &variables);
        let response: LatestResponse =
            parse_graphql(&self.post_body(Self::api_url(), body).await?.body)?;
        let mangas: Vec<SManga> = response.contents.iter().map(hit_to_manga).collect();
        Ok(MangasPage {
            has_next_page: mangas.len() >= usize::try_from(PAGE_LIMIT).unwrap_or(usize::MAX),
            mangas,
        })
    }

    async fn post_body(&self, url: String, body: String) -> Result<Response, SourceError> {
        self.net
            .send(Request::post(url, body.into_bytes()).header("Content-Type", "application/json"))
            .await?
            .success()
    }

    async fn range_request(&self, url: &str, range: String) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("Range", range))
            .await
    }

    async fn fetch_range(&self, url: &str, first: u64, last: u64) -> Result<Vec<u8>, SourceError> {
        let response = self
            .range_request(url, format!("bytes={first}-{last}"))
            .await?;
        partial(response).map(|response| response.body)
    }

    async fn zip_entries(&self, url: &str) -> Result<Vec<Entry>, SourceError> {
        let response = self
            .range_request(url, format!("bytes=-{MAX_EOCD_SEARCH}"))
            .await?;
        let response = partial(response)?;
        let total = header_value(&response, "content-range")
            .and_then(|value| value.rsplit('/').next())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .ok_or_else(io_error)?;
        let located = locate(&response.body, total)?;
        let directory = if let Some(bytes) = located.in_tail {
            bytes
        } else {
            let last = located.range.end.saturating_sub(1);
            self.fetch_range(url, located.range.start, last).await?
        };
        parse_entries(&directory, located.zip_start)
    }

    async fn read_entry(&self, url: &str, entry: &Entry) -> Result<Vec<u8>, SourceError> {
        let range = entry_range(entry);
        let bytes = self.fetch_range(url, *range.start(), *range.end()).await?;
        entry_payload(&bytes, entry)
    }

    async fn page_urls(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let distribution_id = chapter
            .memo
            .get("distributionId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&chapter.url)
            .to_owned();
        let content_url = format!(
            "{}/content?distributionId={distribution_id}",
            Self::viewer_url()
        );
        let content: ViewerResponse = self.get_json(content_url).await?;
        let mut access_url = format!("{}/access-provider", Self::viewer_url());
        if content.content_type != "main" {
            access_url.push('/');
            access_url.push_str(&content.content_type);
        }
        access_url.push_str("?contentId=");
        access_url.push_str(&content.content_id);
        access_url.push_str("&distributionId=");
        access_url.push_str(&distribution_id);
        let access: AccessResponse = self.get_json(access_url).await?;
        let entries = self.zip_entries(&access.url).await?;
        let package = entries
            .iter()
            .find(|entry| entry.name == PACKAGE_ENTRY)
            .ok_or_else(io_error)?;
        let package: MdPackage = parse_json(&self.read_entry(&access.url, package).await?)?;
        let key = resolve_image_key(&access.token)?;
        let mut pages = Vec::with_capacity(package.spine.len());
        for (index, item) in package.spine.iter().enumerate() {
            let entry = entries
                .iter()
                .find(|entry| entry.name == item.href)
                .ok_or_else(io_error)?;
            let data = format!(
                "{{\"localHeaderOffset\":{},\"compressedSize\":{},\"method\":{},\"key\":{}}}",
                entry.header_offset,
                entry.compressed_size,
                entry.method,
                json_string(&key)
            );
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{}#{data}", access.url)),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        if response.code == 500 {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        parse_json(&response.success()?.body)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/titles/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let id = chapter
            .memo
            .get("distributionId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&chapter.url);
        format!("{BASE_URL}/viewer/mdviewer/browser/{id}")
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
impl Source for Mangasaison {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(hidden) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hidden;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular_page(page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.latest_page(page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let request = Request::post(
            ALGOLIA_URL.to_owned(),
            search_body(query, page).into_bytes(),
        )
        .header("Content-Type", "application/json")
        .header("X-Algolia-Application-Id", ALGOLIA_APP_ID)
        .header("X-Algolia-Api-Key", ALGOLIA_API_KEY);
        let response: SearchResponse = self.post_json(request).await?;
        Ok(MangasPage {
            mangas: response.hits.iter().map(hit_to_manga).collect(),
            has_next_page: response.page + 1 < response.pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title_id = manga
            .url
            .parse::<i64>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let variables = format!("{{\"titleId\":{title_id},\"limit\":0,\"sortType\":\"desc\"}}");
        let body = graphql_body("bookTitleDetail", DETAILS_QUERY, &variables);
        let response: DetailsResponse =
            parse_graphql(&self.post_body(Self::api_url(), body).await?.body)?;
        let hidden_locked = self.is_hidden_locked();
        let chapters = response
            .contents
            .iter()
            .filter(|content| !hidden_locked || (!content.is_locked() && !content.is_preview()))
            .map(|content| {
                content_to_chapter(content, parse_tokyo_date(content.sales_start_at.as_deref()))
            })
            .collect();
        Ok(MangaUpdate {
            manga: title_to_manga(&response.title),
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
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.page_urls(chapter).await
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
        let bare = url.split('#').next().unwrap_or_default();
        let fetched = self.fetch_to_file(bare).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn builds_the_popular_graphql_body() {
        let body = graphql_body(
            "storeLatestWeeklySalesRankings",
            POPULAR_QUERY,
            "{\"genreIds\":[\"overall\"],\"limit\":30}",
        );
        let value: serde_json::Value = serde_json::from_str(&body).expect("valid json");
        assert_eq!(
            *value.get("operationName").unwrap(),
            "storeLatestWeeklySalesRankings"
        );
        assert_eq!(*value.get("variables").unwrap().get("limit").unwrap(), 30);
        assert!(
            value
                .get("query")
                .unwrap()
                .as_str()
                .expect("query")
                .contains("storeLatestWeeklySalesRankings")
        );
        assert!(!body.contains("extensions"));
    }

    #[test]
    fn builds_the_search_body_in_declaration_order() {
        let body = search_body("love", 2);
        assert!(body.starts_with("{\"query\":\"love\",\"page\":1,\"hitsPerPage\":36,"));
        assert!(
            body.ends_with("\"attributesToHighlight\":[]}")
                || body.contains("\"attributesToHighlight\":[],")
        );
    }

    #[test]
    fn tokyo_dates_are_parsed_in_jst() {
        assert_eq!(
            parse_tokyo_date(Some("2026-11-19 00:00:00")),
            1_795_014_000_000
        );
        assert_eq!(
            parse_tokyo_date(Some("2026-08-20 00:00:00")),
            1_787_151_600_000
        );
        assert_eq!(parse_tokyo_date(None), 0);
        assert_eq!(parse_tokyo_date(Some("nonsense")), 0);
    }

    #[test]
    fn chapter_urls_prefer_the_memo_id() {
        let chapter = SChapter {
            url: "locked".to_owned(),
            name: String::new(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: {
                let mut memo = serde_json::Map::new();
                memo.insert(
                    "distributionId".to_owned(),
                    serde_json::Value::from("readable"),
                );
                memo
            },
            ..SChapter::default()
        };
        assert_eq!(
            Mangasaison::chapter_url(&chapter),
            "https://mechacomi.jp/viewer/mdviewer/browser/readable"
        );
    }
}
