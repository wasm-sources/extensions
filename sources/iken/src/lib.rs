mod dto;
mod filters;
mod i18n;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    Chapter, ChapterDto, Genre, MangaDto, PageResponse, PostsResponse, SearchResponse, ViewQuery,
    sort_pages,
};
use crate::filters::{
    GENRE_KEY, SORT_DIRECTION_KEY, SORT_KEY, STATUS_KEY, TYPE_KEY, build_filters,
    parse_search_params,
};
use crate::i18n::strings;
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SHOW_LOCKED_CHAPTER_PREF_KEY: &str = "pref_show_locked_chapters";
const ONE_HOUR_MS: i64 = 3_600_000;

static USE_CHAPTERS_API: LazyLock<Mutex<HashMap<i64, bool>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct NovelIdsCache {
    ids: Option<HashSet<i32>>,
    fetched_at: i64,
}

pub struct Iken {
    config: Site,
    api_url: String,
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<Genre>>>,
    show_locked_chapters: Mutex<bool>,
    skipped_pages: Mutex<HashMap<String, i32>>,
    novel_ids: AsyncMutex<NovelIdsCache>,
    shield_fetched: AtomicBool,
}

impl Iken {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let api_url = config.api_url();
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            api_url,
            info,
            net,
            now,
            genres: Mutex::new(None),
            show_locked_chapters: Mutex::new(false),
            skipped_pages: Mutex::new(HashMap::new()),
            novel_ids: AsyncMutex::new(NovelIdsCache {
                ids: None,
                fetched_at: 0,
            }),
            shield_fetched: AtomicBool::new(false),
        }
    }

    fn show_locked(&self) -> bool {
        self.show_locked_chapters.lock().is_ok_and(|guard| *guard)
    }

    fn use_chapters_api(&self) -> bool {
        USE_CHAPTERS_API
            .lock()
            .ok()
            .and_then(|map| map.get(&self.config.id).copied())
            .unwrap_or(false)
    }

    fn set_use_chapters_api(&self, value: bool) {
        if let Ok(mut map) = USE_CHAPTERS_API.lock() {
            map.insert(self.config.id, value);
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.show_locked();
        vec![Preference::SwitchPreference {
            key: Some(SHOW_LOCKED_CHAPTER_PREF_KEY.to_owned()),
            title: Some(
                strings(&self.config.lang)
                    .show_inaccessible_title
                    .to_owned(),
            ),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn send_with_shield(&self, build: impl Fn() -> Request) -> Result<Response, SourceError> {
        let response = self.net.send(build()).await?;
        if response.code == 403 && !self.shield_fetched.swap(true, Ordering::Relaxed) {
            let _response = self
                .net
                .send(Request::get(self.config.base_url.clone()))
                .await;
            return self.net.send(build()).await;
        }
        Ok(response)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .send_with_shield(|| Request::get(url.clone()))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json decode error: {error}")))
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let genres: Vec<Genre> = self
            .get_json(format!("{}/api/genres", self.api_url))
            .await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn update_views(&self, post_id: Option<i32>, chapter_id: Option<i32>) {
        if !self.config.send_update_views || (post_id.is_none() && chapter_id.is_none()) {
            return;
        }
        let Ok(body) = serde_json::to_vec(&ViewQuery {
            post_id,
            chapter_id,
        }) else {
            return;
        };
        let req = Request::post(format!("{}/api/analytics/updateViews", self.api_url), body)
            .header("Content-Type", "application/json; charset=utf-8");
        let _response = self.net.send(req).await;
    }

    async fn novel_ids(&self) -> Result<HashSet<i32>, SourceError> {
        let mut cache = self.novel_ids.lock().await;
        let now = (self.now)();
        if let Some(ids) = &cache.ids
            && now.saturating_sub(cache.fetched_at) < ONE_HOUR_MS
        {
            return Ok(ids.clone());
        }
        let mut ids = HashSet::new();
        let mut page = 1i32;
        loop {
            let mut url = Url::parse(&format!("{}/api/posts", self.api_url))
                .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
            url.query_pairs_mut()
                .append_pair("page", &page.to_string())
                .append_pair("perPage", "100");
            page += 1;
            let data: PostsResponse = self.get_json(url.to_string()).await?;
            let empty = data.novel_posts.is_empty();
            for post in data.novel_posts {
                ids.insert(post.id);
            }
            if empty || ids.len() >= data.novel_total_count {
                break;
            }
        }
        cache.ids = Some(ids.clone());
        cache.fetched_at = (self.now)();
        drop(cache);
        Ok(ids)
    }

    async fn search_query(
        &self,
        page: i32,
        query: &str,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/api/query", self.api_url))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("perPage", &self.config.per_page.to_string());
            pairs.append_pair("searchTerm", query.trim());
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        let key = url.to_string();
        let mut skipped = if page == 1 {
            0
        } else {
            self.skipped_pages
                .lock()
                .ok()
                .and_then(|map| map.get(&key).copied())
                .unwrap_or(0)
        };

        loop {
            let current_page = page + skipped;
            let mut page_url = url.clone();
            page_url
                .query_pairs_mut()
                .append_pair("page", &current_page.to_string());
            let data: SearchResponse = self.get_json(page_url.to_string()).await?;
            let novel_ids = if self.config.hide_novels_listed_as_comics {
                self.novel_ids().await?
            } else {
                HashSet::new()
            };
            let mangas: Vec<SManga> = data
                .posts
                .into_iter()
                .filter(|post| !post.is_novel() && !novel_ids.contains(&post.id))
                .map(|post| post.to_smanga())
                .collect();
            let has_next_page = data.total_count > current_page * self.config.per_page;
            if !mangas.is_empty() || !has_next_page {
                if let Ok(mut map) = self.skipped_pages.lock() {
                    if has_next_page && skipped > 0 {
                        map.insert(key, skipped);
                    } else {
                        map.remove(&key);
                    }
                }
                return Ok(MangasPage {
                    mangas,
                    has_next_page,
                });
            }
            skipped += 1;
        }
    }

    async fn get_manga_details(&self, slug: &str) -> Result<MangaDto, SourceError> {
        let mut url = Url::parse(&format!("{}/api/post", self.api_url))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.query_pairs_mut().append_pair("postSlug", slug);
        let data: MangaDto = self.get_json(url.to_string()).await?;
        if data.post.is_novel() {
            return Err(SourceError::Other("Novels are unsupported".to_owned()));
        }
        self.update_views(Some(data.post.id), None).await;
        Ok(data)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(slug) = segments.get(1).copied() else {
            return Err(SourceError::Other("Unsupported URL".to_owned()));
        };
        let details = self.get_manga_details(slug).await?;
        let mut manga = details.post.to_smanga();
        manga.initialized = true;
        Ok(Some(manga))
    }

    fn visible_chapters(
        &self,
        chapters: &[Chapter],
        slug: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let show_locked = self.show_locked();
        chapters
            .iter()
            .filter(|chapter| show_locked || !chapter.is_locked())
            .map(|chapter| chapter.to_schapter(Some(slug)))
            .collect()
    }

    async fn fetch_update_via_chapters_api(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = substring_before_last(&manga.url, '#').to_owned();
        let id = substring_after_last(&manga.url, '#').to_owned();

        let (updated_manga, manga_chapters) = if fetch_details {
            let details = self.get_manga_details(&slug).await?;
            let visible = self.visible_chapters(&details.post.chapters, &slug)?;
            let mut smanga = details.post.to_smanga();
            smanga.initialized = true;
            (smanga, visible)
        } else {
            let mut smanga = manga;
            smanga.initialized = true;
            (smanga, Vec::new())
        };

        let chapters_result = if fetch_chapters {
            let dto: ChapterDto = self
                .get_json(format!("{}/api/chapters?postId={id}", self.api_url))
                .await?;
            self.visible_chapters(&dto.post.chapters, &slug)?
        } else {
            chapters
        };

        let updated_chapters = if chapters_result.len() <= manga_chapters.len() {
            self.set_use_chapters_api(false);
            manga_chapters
        } else {
            chapters_result
        };

        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let slug = substring_before_last(&manga.url, '#');
        format!("{}/series/{slug}", self.config.base_url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let series_slug = chapter
            .memo
            .get("seriesSlug")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing chapter seriesSlug".to_owned()))?;
        let slug = chapter
            .memo
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
        Ok(format!(
            "{}/series/{series_slug}/{slug}",
            self.config.base_url
        ))
    }

    async fn fetch_to_file(&self, url: &str, no_cache: bool) -> Result<Fetched, SourceError> {
        let mut req = Request::get(url);
        if no_cache {
            req = req.header("Cache-Control", "no-cache");
        }
        Ok(self.net.send(req).await?.success()?.into_fetched())
    }
}

fn substring_before_last(value: &str, delimiter: char) -> &str {
    value
        .rsplit_once(delimiter)
        .map_or(value, |(before, _)| before)
}

fn substring_after_last(value: &str, delimiter: char) -> &str {
    value
        .rsplit_once(delimiter)
        .map_or(value, |(_, after)| after)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Iken {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let params = [(SORT_KEY, "totalViews".to_owned())];
        self.search_query(page, "", &params).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let params = [(SORT_KEY, "lastChapterAddedAt".to_owned())];
        self.search_query(page, "", &params).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let parsed = parse_search_params(filters);
        let mut params = vec![
            (STATUS_KEY, parsed.status.to_owned()),
            (TYPE_KEY, parsed.series_type.to_owned()),
            (SORT_KEY, parsed.sort.to_owned()),
            (SORT_DIRECTION_KEY, parsed.sort_direction.to_owned()),
        ];
        if !parsed.genre_indices.is_empty() {
            let genres = self.load_genres().await?;
            let ids: Vec<String> = parsed
                .genre_indices
                .iter()
                .filter_map(|&idx| genres.get(idx))
                .map(|genre| genre.id.to_string())
                .collect();
            if !ids.is_empty() {
                params.push((GENRE_KEY, ids.join(",")));
            }
        }
        self.search_query(page, query, &params).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(build_filters(&self.config.lang, Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(build_filters(&self.config.lang, None))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.show_locked_chapters.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if self.use_chapters_api() {
            return self
                .fetch_update_via_chapters_api(manga, chapters, fetch_details, fetch_chapters)
                .await;
        }
        let slug = substring_before_last(&manga.url, '#').to_owned();
        let details = self.get_manga_details(&slug).await?;
        let mut updated_manga = details.post.to_smanga();
        updated_manga.initialized = true;

        if details
            .total_chapter_count
            .is_some_and(|total| total > details.post.chapters.len())
        {
            self.set_use_chapters_api(true);
            return self
                .fetch_update_via_chapters_api(
                    updated_manga,
                    chapters,
                    fetch_details,
                    fetch_chapters,
                )
                .await;
        }
        let updated_chapters = self.visible_chapters(&details.post.chapters, &slug)?;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| self.chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter
            .memo
            .get("id")
            .and_then(serde_json::Value::as_i64)
            .and_then(|value| i32::try_from(value).ok())
            .ok_or_else(|| SourceError::Other("Refresh Chapter List".to_owned()))?;
        if self.config.chapter_pages_from_html {
            let chapter_url = self.chapter_url(chapter)?;
            let response = self
                .send_with_shield(|| Request::get(chapter_url.clone()))
                .await?
                .success()?;
            let body = response.text();
            let pages = parse_html_pages(&body, &chapter_url)?;
            self.update_views(None, Some(id)).await;
            return Ok(pages);
        }
        let data = self
            .get_json::<PageResponse>(format!("{}/api/chapter?chapterId={id}", self.api_url))
            .await?
            .chapter;
        if data.is_short_link_locked {
            return Err(SourceError::Other("Chapter locked (short link)".to_owned()));
        }
        if data.is_locked_by_coins {
            return Err(SourceError::Other(
                "Chapter locked (coins required)".to_owned(),
            ));
        }
        if data.is_permanently_locked {
            return Err(SourceError::Other("Chapter permanently locked".to_owned()));
        }
        self.update_views(None, Some(id)).await;
        Ok(sort_pages(data.images, self.config.sort_pages_by_filename))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
            .fetch_to_file(&url, self.config.has_quirk(Quirk::ImageNoCache))
            .await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url, false).await
    }
}

fn parse_html_pages(html: &str, chapter_url: &str) -> Result<Vec<Page>, SourceError> {
    let base = Url::parse(chapter_url)
        .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
    let selector = Selector::parse("img[data-reader-page-image], .comic-images-wrapper img")
        .map_err(|error| SourceError::Other(format!("invalid page selector: {error}")))?;
    let doc = Html::parse_document(html);
    let mut pages = Vec::new();
    for (idx, img) in doc.select(&selector).enumerate() {
        let src = img.value().attr("src").unwrap_or_default().trim();
        let image_url = if src.is_empty() {
            String::new()
        } else {
            base.join(src)
                .map_or_else(|_| src.to_owned(), |resolved| resolved.to_string())
        };
        pages.push(Page {
            index: i32::try_from(idx).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            ..Page::default()
        });
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substring_helpers_match_kotlin() {
        assert_eq!(substring_before_last("slug#123", '#'), "slug");
        assert_eq!(substring_after_last("slug#123", '#'), "123");
        assert_eq!(substring_before_last("/zzzz-missing", '#'), "/zzzz-missing");
        assert_eq!(substring_after_last("/zzzz-missing", '#'), "/zzzz-missing");
    }

    #[test]
    fn post_slug_query_encoding_matches_okhttp() {
        let mut url = Url::parse("https://api.orion-scans.com/api/post").unwrap();
        url.query_pairs_mut().append_pair(
            "postSlug",
            "a-livid-lady's-guide-to-getting-even:-how-i-crushed-my-homeland-with-my-mighty-grimoires",
        );
        assert_eq!(
            url.as_str(),
            "https://api.orion-scans.com/api/post?postSlug=a-livid-lady%27s-guide-to-getting-even%3A-how-i-crushed-my-homeland-with-my-mighty-grimoires"
        );
    }
}
