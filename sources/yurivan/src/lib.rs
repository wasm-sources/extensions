mod dto;
mod markdown;
mod nextjs;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    ChapterListDto, ComicSeriesDto, FeedResponse, LdJsonScript, MEMO_CHAPTER_INDEX, MEMO_STORY_ID,
    ReaderChapterResponse,
};
use crate::parse::{BASE_URL, build_filters, chapter_read_url, sort_value, story_feed_url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 2_396_200_775_010_426_393;
const AGE_COOKIE: &str = "age_verified=true";

pub struct Yurivan {
    info: SourceInfo,
    net: Net,
}

impl Yurivan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Yurivan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Yurivan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn rsc_request(url: &str) -> Request {
        Request::get(url)
            .header("Cookie", AGE_COOKIE)
            .header("rsc", "1")
    }

    fn json_request(url: &str) -> Request {
        Request::get(url).header("Cookie", AGE_COOKIE)
    }

    async fn story_feed(
        &self,
        page: i32,
        sort: Option<&str>,
        query: &str,
        tags: &[String],
        excluded_tags: &[String],
    ) -> Result<MangasPage, SourceError> {
        let url = story_feed_url(page, sort, query, tags, excluded_tags);
        let response = self.net.send(Self::json_request(&url)).await?;
        let feed: FeedResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: feed
                .data
                .items
                .iter()
                .map(dto::FeedItem::to_smanga)
                .collect(),
            has_next_page: feed.data.has_more,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Cookie", AGE_COOKIE))
            .await?
            .success()?
            .into_fetched())
    }

    fn memo_value<'a>(chapter: &'a SChapter, key: &str) -> Result<&'a Value, SourceError> {
        chapter
            .memo
            .get(key)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
    }
}

fn ld_json_predicate(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    map.get("type").and_then(Value::as_str) == Some("application/ld+json")
        && map
            .get("children")
            .and_then(Value::as_str)
            .is_some_and(|children| children.contains("\"ComicSeries\""))
}

fn chapter_list_predicate(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.contains_key("storyId") && map.contains_key("chapters"))
}

#[async_trait]
impl Source for Yurivan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        self.story_feed(page, Some("top"), "", &[], &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.story_feed(page, Some("fresh"), "", &[], &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(sort_value);
        self.story_feed(page, sort, query, &[], &[]).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/story/{}", manga.url);
        let body = self
            .net
            .send(Self::rsc_request(&url))
            .await?
            .success()?
            .text();
        let missing = || SourceError::Other("java.lang.NullPointerException: null".to_owned());
        let script = nextjs::extract(&body, &ld_json_predicate).ok_or_else(missing)?;
        let script: LdJsonScript = serde_json::from_value(script)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let series: ComicSeriesDto = serde_json::from_str(&script.children)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let list = nextjs::extract(&body, &chapter_list_predicate).ok_or_else(missing)?;
        let list: ChapterListDto =
            serde_json::from_value(list).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut updated = series.to_smanga(&manga.url);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: list.to_schapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/story/{}", manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let story_id = Self::memo_value(chapter, MEMO_STORY_ID)?;
            let index = Self::memo_value(chapter, MEMO_CHAPTER_INDEX)?;
            chapter_urls.push(Some(chapter_read_url(
                story_id.as_str().unwrap_or_default(),
                index.as_i64().unwrap_or_default(),
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let story_id = Self::memo_value(chapter, MEMO_STORY_ID)?;
        let index = Self::memo_value(chapter, MEMO_CHAPTER_INDEX)?;
        let url = format!(
            "{BASE_URL}/api/reader-chapter?story_id={}&chapter_index={}",
            story_id.as_str().unwrap_or_default(),
            index.as_i64().unwrap_or_default()
        );
        let response = self.net.send(Self::json_request(&url)).await?;
        let parsed: ReaderChapterResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.to_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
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
