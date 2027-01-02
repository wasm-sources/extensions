mod dto;
mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterList, ChapterPage, ComicPage, PageList, SearchPage, Taxon, TaxonList};
use crate::filters::{apply_search_filters, build_filters};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 799_532_610_793_332_430;
const BASE_URL: &str = "https://comicgo.to";
const API_URL: &str = "https://comicgo.to/api/v1";
const PREF_HIDE_LOCKED: &str = "hide_locked";
const REFRESH_REUSE_MS: i64 = 5 * 60 * 1000;

struct SignedChapter {
    urls: Vec<String>,
    fetched_at: i64,
}

pub struct ComicGo {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: AtomicBool,
    taxa: Mutex<Option<Vec<Taxon>>>,
    refreshed: tokio::sync::Mutex<HashMap<String, SignedChapter>>,
}

impl ComicGo {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ComicGo".to_owned(),
                lang: "th".to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: "ComicGo (TH)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: AtomicBool::new(true),
            taxa: Mutex::new(None),
            refreshed: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn load_taxa(&self) -> Result<Vec<Taxon>, SourceError> {
        if let Some(cached) = self.taxa.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let list: TaxonList = self.fetch_json(&format!("{API_URL}/taxa")).await?;
        if let Ok(mut guard) = self.taxa.lock() {
            *guard = Some(list.items.clone());
        }
        Ok(list.items)
    }

    async fn get_comic_page(&self, slug: &str) -> Result<ComicPage, SourceError> {
        self.fetch_json(&format!("{API_URL}/comics/{slug}")).await
    }

    async fn get_chapter_list(
        &self,
        slug: &str,
        first_page: ChapterList,
    ) -> Result<Vec<SChapter>, SourceError> {
        let total_pages = first_page.total_pages;
        let mut all_items = first_page.items;
        for page in 2..=total_pages {
            let next: ChapterList = self
                .fetch_json(&format!(
                    "{API_URL}/comics/{slug}/chapters?order=desc&page={page}"
                ))
                .await?;
            all_items.extend(next.items);
        }
        let hide_locked = self.hide_locked.load(Ordering::Relaxed);
        Ok(all_items
            .into_iter()
            .filter(|chapter| !(hide_locked && chapter.access.gated))
            .map(|chapter| chapter.to_schapter(false))
            .collect())
    }

    async fn get_image_urls(&self, chapter_slug: &str) -> Result<Vec<String>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{API_URL}/chapters/{chapter_slug}/pages"
            )))
            .await?;
        if response.code == 401 {
            return Err(SourceError::Other(
                "ตอนนี้สำหรับสมาชิก กรุณาเข้าสู่ระบบผ่าน WebView (สมัครฟรี)".to_owned(),
            ));
        }
        let response = response.success()?;
        let page_list: PageList = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        page_list
            .pages
            .into_iter()
            .map(|page| {
                base.join(&page.src)
                    .map(String::from)
                    .map_err(|error| SourceError::Other(error.to_string()))
            })
            .collect()
    }

    async fn fresh_urls(&self, slug: &str) -> Result<Vec<String>, SourceError> {
        let mut guard = self.refreshed.lock().await;
        let now = (self.now)();
        if let Some(entry) = guard.get(slug)
            && now - entry.fetched_at < REFRESH_REUSE_MS
        {
            return Ok(entry.urls.clone());
        }
        let urls = self.get_image_urls(slug).await?;
        guard.insert(
            slug.to_owned(),
            SignedChapter {
                urls: urls.clone(),
                fetched_at: now,
            },
        );
        drop(guard);
        Ok(urls)
    }

    fn current_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED.to_owned()),
            title: Some("ซ่อนตอนที่ยังไม่ปลดล็อก".to_owned()),
            summary: Some(
                "ตอนใหม่บางตอนเปิดให้สมาชิกอ่านก่อน 24 ชม. เข้าสู่ระบบผ่าน WebView (สมัครฟรี) เพื่ออ่านได้ทันที"
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked.load(Ordering::Relaxed)),
            default: true,
        }]
    }
}

#[async_trait]
impl Source for ComicGo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(taxa) = self.taxa.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(build_filters(Some(&taxa)));
        }
        let initial = build_filters(None);
        let _preload = self.load_taxa().await;
        Ok(initial)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/search?page={page}&limit=60&sort=popular");
        let result: SearchPage = self.fetch_json(&url).await?;
        Ok(MangasPage {
            mangas: result
                .hits
                .iter()
                .map(|hit| hit.comic.to_smanga(false))
                .collect(),
            has_next_page: page < result.total_pages,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/search?page={page}&limit=60&sort=latest");
        let result: SearchPage = self.fetch_json(&url).await?;
        Ok(MangasPage {
            mangas: result
                .hits
                .iter()
                .map(|hit| hit.comic.to_smanga(false))
                .collect(),
            has_next_page: page < result.total_pages,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let taxa = self.load_taxa().await.ok();
        let mut url = Url::parse(&format!("{API_URL}/search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("limit", "60")
            .append_pair("q", query);
        apply_search_filters(&mut url, filters, taxa.as_deref());
        let result: SearchPage = self.fetch_json(url.as_str()).await?;
        Ok(MangasPage {
            mangas: result
                .hits
                .iter()
                .map(|hit| hit.comic.to_smanga(false))
                .collect(),
            has_next_page: page < result.total_pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic_page = self.get_comic_page(&manga.url).await?;
        let updated_manga = if fetch_details {
            comic_page.comic.to_smanga(true)
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapter_list(&manga.url, comic_page.chapters)
                .await?
        } else {
            chapters
        };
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
        Ok((
            manga.map(|item| format!("{BASE_URL}/comic/{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/read/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let urls = self.get_image_urls(&chapter.url).await?;
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{url}#{}/{index}", chapter.url)),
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
        let raw_url = self.image_url(page).await?;
        let response = self.net.send(Request::get(&raw_url)).await?;
        let final_response = if response.code == 403
            && let Ok(parsed) = Url::parse(&raw_url)
            && let Some(fragment) = parsed.fragment()
            && parsed.query_pairs().any(|(k, _)| k == "verify")
            && let Some((slug, idx_str)) = fragment.split_once('/')
            && let Ok(idx) = idx_str.parse::<usize>()
        {
            let urls = self.fresh_urls(slug).await?;
            let fresh = urls
                .get(idx)
                .ok_or_else(|| SourceError::Other("page index out of range".to_owned()))?;
            self.net.send(Request::get(fresh)).await?.success()?
        } else {
            response.success()?
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(final_response.into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("comicgo.to") {
            return Ok(false);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        Ok(matches!(first, Some("comic" | "read")) && second.is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("comicgo.to") {
            return Err(SourceError::NotFound);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        let comic_slug = match (first, second) {
            (Some("comic"), Some(slug)) => slug.to_owned(),
            (Some("read"), Some(slug)) => {
                let page: ChapterPage = self
                    .fetch_json(&format!("{API_URL}/chapters/{slug}"))
                    .await?;
                page.comic.slug
            }
            _ => return Err(SourceError::NotFound),
        };
        let manga = self
            .get_comic_page(&comic_slug)
            .await?
            .comic
            .to_smanga(true);
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.current_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(val) = value
        {
            self.hide_locked.store(val, Ordering::Relaxed);
        }
        Ok(self.current_preferences())
    }
}
