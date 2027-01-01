mod chapters;
mod crypto;
mod dto;
mod filters;
mod languages;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response, nextjs};
use scraper::Html;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterListDto, FilterDataDto, ReaderChapterDto, ReaderDto, ReaderPageDto};
use crate::filters::{LATEST_SORT, POPULAR_SORT};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://yaoi.me";
const PREF_DEDUPE: &str = "pref_dedupe_chapters";
const PREF_DEDUPE_TITLE: &str = "Deduplicate chapters";
const PREF_DEDUPE_SUMMARY: &str = "Show each chapter once, like the site's \"Deduplicate chapters & clean order\". Extras and unnumbered chapters are hidden.";
const IMAGE_WIDTHS: [i32; 9] = [90, 140, 200, 260, 360, 500, 720, 1000, 1400];

pub struct Yaoime {
    info: SourceInfo,
    net: Net,
    clock: Clock,
    dedupe: Mutex<bool>,
    filter_data: Mutex<Option<FilterDataDto>>,
}

impl Yaoime {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: languages::source_id(lang).unwrap_or_default(),
                name: "Yaoi.me".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Yaoi.me ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            clock: now,
            dedupe: Mutex::new(false),
            filter_data: Mutex::new(None),
        }
    }

    fn dedupe_enabled(&self) -> bool {
        self.dedupe.lock().is_ok_and(|guard| *guard)
    }

    fn cached_data(&self) -> Option<FilterDataDto> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get(&self, request: Request) -> Result<Response, SourceError> {
        self.net.send(request).await?.success()
    }

    async fn load_filter_data(&self) -> Result<(), SourceError> {
        let response = self.get(Request::get(format!("{BASE_URL}/browse"))).await?;
        let content_type = content_type(&response);
        let body = response.text();
        let data: FilterDataDto = nextjs::extract(&content_type, body.as_bytes(), |value| {
            has_keys(
                value,
                &[
                    "genres",
                    "tags",
                    "types",
                    "statuses",
                    "content",
                    "demographics",
                ],
            )
        })?;
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data);
        }
        Ok(())
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        sort: (i32, bool),
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !changes.is_empty() && self.cached_data().is_none() {
            let _preload = self.load_filter_data().await;
        }
        let data = self.cached_data();
        let url = filters::search_url(
            &self.info.lang.to_lowercase(),
            page,
            query,
            sort,
            changes,
            data.as_ref(),
        );
        let body = self.get(Request::get(url)).await?.text();
        parse::browse_page(&Html::parse_document(&body))
    }

    async fn reader_chapter(
        &self,
        series: i32,
        chapter: i64,
    ) -> Result<ReaderChapterDto, SourceError> {
        let path = format!("/api/reader/chapter?s={series}&c={chapter}");
        let time = (self.clock)();
        let signature = crypto::signature(&path, time)?;
        let time_text = time.to_string();
        let request = Request::get(format!("{BASE_URL}{path}"))
            .header("x-yf-t", time_text.as_str())
            .header("x-yf-s", signature.as_str());
        let body = self.get(request).await?.text();
        let reader: ReaderDto =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(reader.chapter)
    }

    async fn scanlator_names(
        &self,
        list: &ChapterListDto,
    ) -> Result<HashMap<String, String>, SourceError> {
        let Some(variant) = list.groups.first().and_then(|group| group.variants.first()) else {
            return Ok(HashMap::new());
        };
        Ok(self.reader_chapter(variant.s, variant.id).await?.sources)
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

fn has_keys(value: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|key| value.get(*key).is_some())
}

fn content_type(response: &Response) -> String {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
        .map_or_else(String::new, |(_, value)| value.clone())
}

fn parse_series(
    body: &str,
    content_type: &str,
    fetch_chapters: bool,
) -> Result<(SManga, Option<ChapterListDto>), SourceError> {
    let doc = Html::parse_document(body);
    let series = parse::series_ld(&doc)?;
    let details = parse::details(&doc, &series)?;
    let list = if fetch_chapters {
        nextjs::extract_optional::<ChapterListDto, _>(content_type, body.as_bytes(), |value| {
            has_keys(value, &["groups", "sources"])
        })?
    } else {
        None
    };
    Ok((details, list))
}

fn reader_pages(pages: &[ReaderPageDto], hashes: &[String]) -> Result<Vec<Page>, SourceError> {
    pages
        .iter()
        .enumerate()
        .map(|(index, page)| {
            let hash = hashes
                .get(index)
                .ok_or_else(|| SourceError::Other("missing page hash".to_owned()))?;
            let width = page.w.filter(|width| *width > 0).and_then(|width| {
                IMAGE_WIDTHS
                    .iter()
                    .copied()
                    .find(|candidate| *candidate >= width)
            });
            let suffix = width.map_or_else(String::new, |width| format!("?w={width}"));
            Ok(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/i/p/{hash}{suffix}")),
                music_key: None,
            })
        })
        .collect()
}

fn chapter_source(chapter: &SChapter) -> Option<i32> {
    chapter
        .memo
        .get(chapters::MEMO_SOURCE)
        .and_then(Value::as_i64)
        .and_then(|source| i32::try_from(source).ok())
}

#[async_trait]
impl Source for Yaoime {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build(&self.info.lang, self.cached_data().as_ref()))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_DEDUPE.to_owned()),
            title: Some(PREF_DEDUPE_TITLE.to_owned()),
            summary: Some(PREF_DEDUPE_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.dedupe_enabled()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(on) = value
            && let Ok(mut guard) = self.dedupe.lock()
        {
            *guard = on;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", (POPULAR_SORT, false), &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", (LATEST_SORT, false), &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters::sort_from(filters, POPULAR_SORT);
        self.search_page(page, query, sort, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .get(Request::get(format!("{BASE_URL}/series/{}", manga.url)))
            .await?;
        let content_type = content_type(&response);
        let body = response.text();
        let (details, list) = parse_series(&body, &content_type, fetch_chapters)?;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let chapters = match list {
            Some(list) => {
                let mut scanlators = list.sources.clone();
                scanlators.extend(self.scanlator_names(&list).await?);
                chapters::to_chapters(
                    &list,
                    &self.info.lang.to_lowercase(),
                    self.dedupe_enabled(),
                    &scanlators,
                )
            }
            None => Vec::new(),
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                chapter_source(chapter)
                    .map(|source| format!("{BASE_URL}/chapter/{source}/{}", chapter.url))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let series = chapter_source(chapter)
            .ok_or_else(|| SourceError::Other("missing chapter source".to_owned()))?;
        let chapter_id: i64 = chapter
            .url
            .parse()
            .map_err(|error: std::num::ParseIntError| SourceError::Other(error.to_string()))?;
        let reader = self.reader_chapter(series, chapter_id).await?;
        let hashes = match reader.sealed.as_deref() {
            Some(sealed) => crypto::unseal(sealed)?,
            None => reader.pages.iter().map(|page| page.hash.clone()).collect(),
        };
        reader_pages(&reader.pages, &hashes)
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
