mod decrypt;
mod dto;
mod filters;
mod html;
mod markdown;
mod parse;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use futures_util::future::try_join_all;
use scraper::Html;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    CatalogueEntry, ChapterItem, FeedContainer, FeedEntry, FeedEntryResponse, FeedResponse,
    NodeChapter, NodeChapterContainer, SeriesMetadata, WorkerListResponse, WorkerPost,
};
use crate::parse::format_chapter_number;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://seikowo-app.blogspot.com";
const WORKER_API: &str = "https://seikowo.shimakazevn.workers.dev/api/v1/posts";
const WORKER_BLOG_ID: &str = "5099059547407963215";
const FEED_BATCH: i32 = 150;
const PAGE_SIZE: usize = 30;
const PAGE_STEP: i32 = 30;
const POPULAR_LIMIT: usize = 10;

pub struct Seikowo {
    info: SourceInfo,
    net: Net,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkerListRequest {
    action: &'static str,
    labels: Vec<String>,
    max_results: i32,
    fetch_fields: &'static str,
    blog_id: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkerGetRequest {
    action: &'static str,
    id: String,
    fetch_fields: &'static str,
    blog_id: &'static str,
}

impl Seikowo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 3_049_157_397_733_640_125,
                name: "Seikowo".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Seikowo ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn post_json<T: DeserializeOwned>(&self, body: &str) -> Result<T, SourceError> {
        let request = Request::post(WORKER_API, body.as_bytes().to_vec())
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn feed_url(max_results: i32, start_index: i32) -> String {
        format!(
            "{BASE_URL}/feeds/posts/default?alt=json&orderby=updated&max-results={max_results}&start-index={start_index}"
        )
    }

    async fn fetch_catalogue_feed(
        &self,
        start_index: i32,
        max_results: i32,
    ) -> Result<FeedContainer, SourceError> {
        let feed: FeedResponse = self
            .get_json(&Self::feed_url(max_results, start_index))
            .await?;
        Ok(feed.feed)
    }

    async fn fetch_catalogue_entries(&self) -> Result<Vec<CatalogueEntry>, SourceError> {
        let first = self.fetch_catalogue_feed(1, FEED_BATCH).await?;
        let fallback = first.entry.as_ref().map_or(0, Vec::len);
        let total = first
            .total_results
            .as_ref()
            .and_then(|value| value.value.as_deref())
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or_else(|| i32::try_from(fallback).unwrap_or(0));
        let mut starts = Vec::new();
        let mut start = FEED_BATCH + 1;
        while start <= total {
            starts.push(start);
            start += FEED_BATCH;
        }
        let rest = try_join_all(
            starts
                .into_iter()
                .map(|start| self.fetch_catalogue_feed(start, FEED_BATCH)),
        )
        .await?;
        let mut entries = Vec::new();
        for feed in std::iter::once(first).chain(rest) {
            for entry in feed.entry.iter().flatten() {
                if let Some(entry) = Self::to_catalogue_entry(entry) {
                    entries.push(entry);
                }
            }
        }
        Ok(entries)
    }

    fn to_catalogue_entry(entry: &FeedEntry) -> Option<CatalogueEntry> {
        let metadata = Self::parse_metadata(entry.content.as_ref()?.value.as_deref())?;
        let post_id = entry
            .id
            .as_ref()?
            .value
            .as_deref()?
            .rsplit_once("post-")
            .map_or("", |(_, id)| id)
            .to_owned();
        if post_id.is_empty() {
            return None;
        }
        let absolute = entry
            .link
            .iter()
            .flatten()
            .find(|link| link.rel.as_deref() == Some("alternate"))?
            .href
            .as_deref()?;
        let url = Self::to_relative_url(absolute)?;
        let thumbnail_url = metadata.cover_image.clone().or_else(|| {
            entry
                .thumbnail
                .as_ref()
                .and_then(|thumbnail| thumbnail.url.clone())
        });
        Some(CatalogueEntry {
            post_id,
            title: html::html_text(&metadata.title),
            url,
            thumbnail_url,
            updated_at: parse_date(entry.updated.as_ref().and_then(|v| v.value.as_deref())),
            published_at: parse_date(entry.published.as_ref().and_then(|v| v.value.as_deref())),
            comments_count: entry
                .comments_count
                .as_ref()
                .and_then(|value| value.value.as_deref())
                .and_then(|value| value.parse::<i32>().ok())
                .unwrap_or(0),
            status_term: status_term(entry, &metadata),
            genres: genre_terms(entry, &metadata),
        })
    }

    fn to_relative_url(url: &str) -> Option<String> {
        let parsed = Url::parse(url).ok()?;
        let base = Url::parse(BASE_URL).ok()?;
        if parsed.host_str() != base.host_str() {
            return None;
        }
        let path = parsed.path();
        match parsed.query() {
            Some(query) if !query.is_empty() => Some(format!("{path}?{query}")),
            _ => Some(path.to_owned()),
        }
    }

    async fn fetch_post_id(&self, manga_url: &str) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{manga_url}")))
            .await?
            .success()?;
        parse::post_id(&response.text())
            .ok_or_else(|| SourceError::Other("Cannot find post ID".to_owned()))
    }

    async fn fetch_feed_entry(&self, post_id: &str) -> Result<FeedEntry, SourceError> {
        let entry: FeedEntryResponse = self
            .get_json(&format!(
                "{BASE_URL}/feeds/posts/default/{post_id}?alt=json"
            ))
            .await?;
        Ok(entry.entry)
    }

    fn parse_metadata(content: Option<&str>) -> Option<SeriesMetadata> {
        let content = content.filter(|text| !text.trim().is_empty())?;
        let json = parse::metadata_json(content)?;
        serde_json::from_str(&json).ok()
    }

    fn chapter_reader_url(source_path: &str, series_id: &str, number: &str) -> String {
        let mut url = Url::parse(&format!("{BASE_URL}{source_path}")).map_or_else(
            |_| format!("{BASE_URL}{source_path}"),
            |url| url.to_string(),
        );
        url.push_str(if url.contains('?') { "&ch=" } else { "?ch=" });
        url.push_str(&encode_query(number));
        url.push_str("&sid=");
        url.push_str(&encode_query(series_id));
        url.strip_prefix(BASE_URL).unwrap_or(&url).to_owned()
    }

    async fn fetch_worker_posts(&self, series_id: &str) -> Result<Vec<WorkerPost>, SourceError> {
        let payload = WorkerListRequest {
            action: "list",
            labels: vec!["Data_Node".to_owned(), format!("Parent_{series_id}")],
            max_results: 50,
            fetch_fields: "items(id,content)",
            blog_id: WORKER_BLOG_ID,
        };
        let body = serde_json::to_string(&payload)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response: WorkerListResponse = self.post_json(&body).await?;
        let items = response.items.unwrap_or_default();
        if items.iter().all(|item| {
            item.content
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
        }) {
            return Ok(items);
        }
        let mut posts = Vec::new();
        for item in items {
            if item
                .content
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
            {
                posts.push(item);
            } else if let Some(id) = item.id
                && let Ok(post) = self.fetch_worker_post(&id).await
            {
                posts.push(post);
            }
        }
        Ok(posts)
    }

    async fn fetch_worker_post(&self, post_id: &str) -> Result<WorkerPost, SourceError> {
        let payload = WorkerGetRequest {
            action: "get",
            id: post_id.to_owned(),
            fetch_fields: "id,content",
            blog_id: WORKER_BLOG_ID,
        };
        let body = serde_json::to_string(&payload)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        self.post_json(&body).await
    }

    fn parse_decrypted_chapters(content: Option<&str>) -> Vec<NodeChapter> {
        let Some(content) = content.filter(|text| !text.trim().is_empty()) else {
            return Vec::new();
        };
        let Some(payload) = parse::secure_payload(content) else {
            return Vec::new();
        };
        let Some(decrypted) = decrypt::decrypt_payload(&payload) else {
            return Vec::new();
        };
        if let Ok(chapters) = serde_json::from_str::<Vec<NodeChapter>>(&decrypted) {
            return chapters;
        }
        serde_json::from_str::<NodeChapterContainer>(&decrypted)
            .ok()
            .and_then(|container| container.chapters)
            .unwrap_or_default()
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

fn encode_query(value: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
    encoded.replace('+', "%20")
}

#[must_use]
pub fn parse_date(raw: Option<&str>) -> i64 {
    raw.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return 0;
    };
    let lowered = status.to_lowercase();
    if lowered.contains("complete") {
        return 2;
    }
    if lowered.contains("ongoing") {
        return 1;
    }
    0
}

fn status_term(entry: &FeedEntry, metadata: &SeriesMetadata) -> Option<String> {
    if let Some(status) = metadata.status.as_deref() {
        let lowered = status.to_lowercase();
        if lowered.contains("complete") {
            return Some("Status_Completed".to_owned());
        }
        if lowered.contains("ongoing") {
            return Some("Status_Ongoing".to_owned());
        }
    }
    entry
        .category
        .iter()
        .flatten()
        .filter_map(|category| category.term.as_deref())
        .find(|term| term.starts_with("Status_"))
        .map(str::to_owned)
}

fn is_internal_label(label: &str) -> bool {
    let lowered = label.to_lowercase();
    lowered.is_empty()
        || lowered.starts_with("id_")
        || lowered.starts_with("type_")
        || lowered.starts_with("status_")
        || lowered.starts_with("parent_")
        || lowered == "data_node"
}

fn genre_terms(entry: &FeedEntry, metadata: &SeriesMetadata) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for term in entry
        .category
        .iter()
        .flatten()
        .filter_map(|category| category.term.as_deref())
        .chain(metadata.tags.iter().flatten().map(String::as_str))
    {
        let label = html::html_text(term);
        let label = label.trim();
        if !is_internal_label(label) && !terms.iter().any(|seen| seen == label) {
            terms.push(label.to_owned());
        }
    }
    terms
}

fn max_per_chapter_number(chapters: Vec<ChapterItem>) -> Vec<ChapterItem> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<ChapterItem>> = HashMap::new();
    for chapter in chapters {
        let key = format!(
            "{:?}:{}",
            chapter.volume,
            format_chapter_number(chapter.number)
        );
        if !groups.contains_key(&key) {
            order.push(key.clone());
            groups.insert(key.clone(), Vec::new());
        }
        if let Some(group) = groups.get_mut(&key) {
            group.push(chapter);
        }
    }
    order
        .into_iter()
        .filter_map(|key| groups.remove(&key))
        .filter_map(|group| {
            let mut best: Option<ChapterItem> = None;
            for item in group {
                let newer = best.as_ref().is_none_or(|current| {
                    parse_date(item.updated_at.as_deref())
                        > parse_date(current.updated_at.as_deref())
                });
                if newer {
                    best = Some(item);
                }
            }
            best
        })
        .collect()
}

fn is_chapter_number_match(number: f64, raw: &str) -> bool {
    match raw.parse::<f64>() {
        Ok(parsed) => (number - parsed).abs() < 0.0001,
        Err(_) => format_chapter_number(number) == raw,
    }
}

fn resolve_series_id(metadata: &SeriesMetadata, entry: &FeedEntry, post_id: &str) -> String {
    metadata
        .series_id
        .clone()
        .or_else(|| {
            entry
                .category
                .iter()
                .flatten()
                .filter_map(|category| category.term.as_deref())
                .find_map(|term| {
                    term.strip_prefix("ID_")
                        .filter(|id| !id.trim().is_empty())
                        .map(str::to_owned)
                })
        })
        .unwrap_or_else(|| post_id.to_owned())
}

fn build_updated_manga(url: &str, metadata: &SeriesMetadata, post_id: &str) -> SManga {
    let mut memo = Map::new();
    memo.insert("postId".to_owned(), Value::from(post_id.to_owned()));
    let mut description = markdown::MarkdownDescription::default();
    let decoded_description = metadata.description.as_deref().map(html::html_text);
    description.description(decoded_description.as_deref());
    let alt_titles: Vec<String> = metadata
        .alternative_titles
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|title| html::html_text(title))
        .collect();
    description.alt_titles(&alt_titles, "Tên khác");

    let genres: Vec<String> = metadata
        .tags
        .iter()
        .flatten()
        .filter(|t| !is_internal_label(t))
        .map(|t| html::html_text(t))
        .collect();
    SManga {
        url: url.to_owned(),
        title: Some(html::html_text(&metadata.title)),
        author: metadata.author.as_deref().map(html::html_text),
        artist: metadata.artist.as_deref().map(html::html_text),
        description: description.build(),
        thumbnail_url: metadata.cover_image.clone(),
        status: parse_status(metadata.status.as_deref()),
        initialized: true,
        alt_titles,
        original_language: genres
            .iter()
            .find_map(|s| ext_common::metadata::comic_type_language(s))
            .map(str::to_owned),
        content_rating: genres
            .iter()
            .any(|s| matches!(s.as_str(), "18+" | "Adult" | "Smut" | "Hentai" | "NSFW"))
            .then_some(ext_common::api::ContentRating::Adults),
        genres,
        genre: metadata.tags.as_ref().map(|tags| {
            let joined = tags
                .iter()
                .filter(|tag| !is_internal_label(tag))
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            html::html_text(&joined)
        }),
        memo,
        ..SManga::default()
    }
}

fn entry_to_manga(entry: &CatalogueEntry) -> SManga {
    let mut memo = Map::new();
    memo.insert("postId".to_owned(), Value::from(entry.post_id.clone()));
    SManga {
        url: entry.url.clone(),
        title: Some(entry.title.clone()),
        thumbnail_url: entry.thumbnail_url.clone(),
        memo,
        ..SManga::default()
    }
}

fn selected_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for Seikowo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: filters::STATUS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Sort By".to_owned(),
                values: filters::SORT
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ])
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
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let doc = self.get_doc(format!("{BASE_URL}/?page={page}")).await?;
        let script_sel = scraper::Selector::parse("script")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let script = doc
            .select(&script_sel)
            .map(|element| element.text().collect::<String>())
            .find(|text| text.contains("window.__POPULAR_POST__"))
            .unwrap_or_default();
        let data = parse::popular_data(&script);
        let mangas = parse::popular_items(&data)
            .into_iter()
            .filter_map(|(title, url, thumbnail)| {
                let relative = Self::to_relative_url(&url)?;
                Some(SManga {
                    url: relative,
                    title: Some(html::html_text(&title)),
                    thumbnail_url: thumbnail,
                    ..SManga::default()
                })
            })
            .take(POPULAR_LIMIT)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let start_index = (page - 1) * PAGE_STEP + 1;
        let feed = self.fetch_catalogue_feed(start_index, PAGE_STEP).await?;
        let raw = feed.entry.unwrap_or_default();
        let mangas = raw
            .iter()
            .filter_map(Self::to_catalogue_entry)
            .map(|entry| entry_to_manga(&entry))
            .collect();
        let total = feed
            .total_results
            .as_ref()
            .and_then(|value| value.value.as_deref())
            .and_then(|value| value.parse::<i32>().ok());
        let count = i32::try_from(raw.len()).unwrap_or(i32::MAX);
        let has_next_page = total.map_or(count >= 30, |total| start_index - 1 + count < total);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = Url::parse(query)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
        {
            let manga = self.get_manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let status = filters::status_value(selected_index(changes, 0));
        let sort = filters::sort_value(selected_index(changes, 1));
        let entries = self.fetch_catalogue_entries().await?;
        let needle = query.to_lowercase();
        let mut filtered: Vec<CatalogueEntry> = entries
            .into_iter()
            .filter(|entry| needle.is_empty() || entry.title.to_lowercase().contains(&needle))
            .filter(|entry| {
                status
                    .as_deref()
                    .is_none_or(|status| entry.status_term.as_deref() == Some(status))
            })
            .collect();
        match sort.as_str() {
            "published" => {
                filtered.sort_by_key(|entry| std::cmp::Reverse(entry.published_at));
            }
            "title" => {
                filtered.sort_by_key(|entry| entry.title.to_lowercase());
            }
            "popular" => {
                filtered.sort_by(|a, b| {
                    b.comments_count
                        .cmp(&a.comments_count)
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                });
            }
            _ => {
                filtered.sort_by_key(|entry| std::cmp::Reverse(entry.updated_at));
            }
        }
        let from = usize::try_from((page - 1) * PAGE_STEP).unwrap_or(0);
        if from >= filtered.len() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let to = (from + PAGE_SIZE).min(filtered.len());
        let mangas = filtered
            .get(from..to)
            .ok_or_else(|| SourceError::Other("invalid filtered index".to_owned()))?
            .iter()
            .map(entry_to_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: to < filtered.len(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let post_id = match manga.memo.get("postId").and_then(Value::as_str) {
            Some(post_id) => post_id.to_owned(),
            None => self.fetch_post_id(&manga.url).await?,
        };
        let entry = self.fetch_feed_entry(&post_id).await?;
        let metadata = Self::parse_metadata(
            entry
                .content
                .as_ref()
                .and_then(|content| content.value.as_deref()),
        )
        .ok_or_else(|| SourceError::Other("Cannot find metadata".to_owned()))?;
        let updated = build_updated_manga(&manga.url, &metadata, &post_id);
        let series_id = resolve_series_id(&metadata, &entry, &post_id);
        let source_path = Url::parse(&format!("{BASE_URL}{}", manga.url)).map_or_else(
            |_| manga.url.split('?').next().unwrap_or("").to_owned(),
            |url| url.path().to_owned(),
        );
        let items: Vec<ChapterItem> = metadata
            .chapters
            .unwrap_or_default()
            .into_iter()
            .filter_map(|chapter| {
                let number = chapter.number.or(chapter.chapter_num)?;
                Some(ChapterItem {
                    volume: chapter.volume,
                    number,
                    title: chapter.title.or(chapter.chapter_title),
                    updated_at: chapter.updated_at.or(chapter.created_at),
                })
            })
            .collect();
        let chapters = max_per_chapter_number(items)
            .into_iter()
            .rev()
            .map(|item| {
                let number = format_chapter_number(item.number);
                let title = item
                    .title
                    .as_deref()
                    .map(|raw| html::html_text(raw).trim().to_owned())
                    .filter(|title| !title.is_empty() && !parse::is_auto_chapter_title(title));
                let name = match title {
                    Some(title) => format!("Chương {number} - {title}"),
                    None => format!("Chương {number}"),
                };
                let name = name.strip_suffix(" - None").unwrap_or(&name).to_owned();
                SChapter {
                    url: Self::chapter_reader_url(&source_path, &series_id, &number),
                    name,
                    number: Some(ext_common::metadata::chapter_number_string(item.number)),
                    volume: item.volume.map(|v| v.to_string()),
                    chapter_number: to_f32(item.number),
                    date_upload: parse_date(item.updated_at.as_deref()),
                    ..SChapter::default()
                }
            })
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let request = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let parameter = |name: &str| {
            request
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let chapter_number = parameter("ch")
            .ok_or_else(|| SourceError::Other("Missing chapter number".to_owned()))?;
        let series_id =
            parameter("sid").ok_or_else(|| SourceError::Other("Missing series ID".to_owned()))?;
        let posts = self.fetch_worker_posts(&series_id).await?;
        let mut chapters: Vec<NodeChapter> = Vec::new();
        for post in &posts {
            chapters.extend(Self::parse_decrypted_chapters(post.content.as_deref()));
        }
        let target = chapters
            .into_iter()
            .filter(|candidate| {
                candidate
                    .number
                    .or(candidate.chapter_num)
                    .is_some_and(|number| is_chapter_number_match(number, &chapter_number))
            })
            .fold(None, |best: Option<NodeChapter>, item| {
                let size = item.images.as_ref().map_or(0, Vec::len);
                let better = best
                    .as_ref()
                    .is_none_or(|current| size > current.images.as_ref().map_or(0, Vec::len));
                Some(if better { item } else { best? })
            });
        let Some(target) = target else {
            return Ok(Vec::new());
        };
        let urls: Vec<String> = target
            .images
            .unwrap_or_default()
            .into_iter()
            .filter_map(|image| image.id.or(image.data_url))
            .map(|url| parse::high_resolution_image_url(&url))
            .collect();
        Ok(urls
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

impl Seikowo {
    #[expect(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "the original compares the URL path suffix case-sensitively"
    )]
    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() || !url.path().ends_with(".html") {
            return Ok(None);
        }
        let manga = SManga {
            url: url.path().to_owned(),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn to_f32(number: f64) -> f32 {
    number as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_urls_keep_the_path_and_query() {
        assert_eq!(
            Seikowo::to_relative_url("https://seikowo-app.blogspot.com/2026/04/x.html?m=1")
                .as_deref(),
            Some("/2026/04/x.html?m=1")
        );
        assert_eq!(
            Seikowo::to_relative_url("https://seikowo-app.blogspot.com/2026/04/x.html").as_deref(),
            Some("/2026/04/x.html")
        );
        assert_eq!(
            Seikowo::to_relative_url("https://other.example/2026/04/x.html"),
            None
        );
    }

    #[test]
    fn reader_urls_carry_chapter_and_series() {
        assert_eq!(
            Seikowo::chapter_reader_url("/2026/04/x.html", "42", "1.5"),
            "/2026/04/x.html?ch=1.5&sid=42"
        );
    }

    #[test]
    fn chapter_numbers_are_matched_numerically() {
        assert!(is_chapter_number_match(1.5, "1.5"));
        assert!(is_chapter_number_match(1.0, "1"));
        assert!(!is_chapter_number_match(1.0, "2"));
    }

    #[test]
    fn duplicate_chapter_numbers_keep_the_newest() {
        let chapters = vec![
            ChapterItem {
                volume: None,
                number: 1.0,
                title: Some("old".to_owned()),
                updated_at: Some("2026-01-01T00:00:00Z".to_owned()),
            },
            ChapterItem {
                volume: None,
                number: 2.0,
                title: None,
                updated_at: Some("2026-01-02T00:00:00Z".to_owned()),
            },
            ChapterItem {
                volume: None,
                number: 1.0,
                title: Some("new".to_owned()),
                updated_at: Some("2026-02-01T00:00:00Z".to_owned()),
            },
        ];
        let picked = max_per_chapter_number(chapters);
        assert_eq!(picked.len(), 2);
        assert_eq!(picked.first().unwrap().number, 1.0);
        assert_eq!(picked.first().unwrap().title.as_deref(), Some("new"));
        assert_eq!(picked.get(1).unwrap().number, 2.0);
    }

    #[test]
    fn internal_labels_are_dropped() {
        assert!(is_internal_label("ID_123"));
        assert!(is_internal_label("Status_Ongoing"));
        assert!(is_internal_label("data_node"));
        assert!(!is_internal_label("Romance"));
    }

    #[test]
    fn status_terms_fall_back_to_categories() {
        assert_eq!(parse_status(Some("Ongoing")), 1);
        assert_eq!(parse_status(Some("Completed")), 2);
        assert_eq!(parse_status(None), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
