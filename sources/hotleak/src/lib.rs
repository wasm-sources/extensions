mod dto;
mod parse;
mod prefs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    MEMO_CREATOR, MEMO_DEPTH, MEMO_IMAGE, MEMO_KIND, MEMO_THUMB, MEMO_VIDEOS, MediaDto,
    is_video_post, memo_i32, memo_str,
};
use crate::parse::{is_reserved, parse_creators, parse_details, parse_entry_image, parse_latest};
use crate::prefs::{MEDIA_PAGE_SIZE, Settings};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hotleak.vip";
const SOURCE_ID: i64 = 2_464_906_110_644_968_706;

pub struct Hotleak {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    settings: Mutex<Settings>,
}

impl Hotleak {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hotleak".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Hotleak ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            settings: Mutex::new(Settings::default()),
        }
    }

    fn base_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn get_html(&self, url: &str) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(String::from_utf8_lossy(&response.body).into_owned())
    }

    async fn fetch_creators(&self, url: &str) -> Result<MangasPage, SourceError> {
        let html = self.get_html(url).await?;
        let base = Url::parse(url).map_err(|err| SourceError::Other(err.to_string()))?;
        Ok(parse_creators(&html, &base))
    }

    async fn fetch_latest(&self, url: &str) -> Result<MangasPage, SourceError> {
        let html = self.get_html(url).await?;
        let base = Url::parse(url).map_err(|err| SourceError::Other(err.to_string()))?;
        Ok(parse_latest(&html, &base))
    }

    async fn fetch_details(&self, slug: &str) -> Result<Option<SManga>, SourceError> {
        let url = format!("{BASE_URL}/{slug}");
        let html = self.get_html(&url).await?;
        let base = Url::parse(&url).map_err(|err| SourceError::Other(err.to_string()))?;
        Ok(parse_details(&html, slug, &base))
    }

    async fn fetch_media_page(
        &self,
        slug: &str,
        page: usize,
    ) -> Result<Vec<MediaDto>, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/{slug}"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("type", "all")
            .append_pair("order", "0");
        let req = Request::get(url.as_str()).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(req).await?.success()?;
        serde_json::from_slice(&response.body).map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn fetch_chapters(
        &self,
        slug: &str,
        known: Vec<SChapter>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let (max_pages, include_videos) = {
            let guard = self
                .settings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (guard.max_pages(), guard.include_videos)
        };
        let known_chapters: Vec<SChapter> = if include_videos {
            known
        } else {
            known.into_iter().filter(|ch| !is_video_post(ch)).collect()
        };
        let known_urls: HashSet<String> = known_chapters.iter().map(|ch| ch.url.clone()).collect();
        let deepest = known_chapters
            .iter()
            .max_by_key(|ch| memo_i32(ch, MEMO_DEPTH).unwrap_or(0));
        let known_depth = deepest.and_then(|ch| memo_i32(ch, MEMO_DEPTH)).unwrap_or(0);
        let depth_matches = deepest
            .and_then(|ch| memo_i32(ch, MEMO_VIDEOS))
            .is_some_and(|v| v == 1)
            == include_videos;
        let stop_at_known =
            depth_matches && usize::try_from(known_depth).is_ok_and(|depth| depth >= max_pages);

        let mut fetched = Vec::new();
        let mut pages_fetched = 0usize;
        let mut complete = false;
        while pages_fetched < max_pages {
            let items = self.fetch_media_page(slug, pages_fetched + 1).await?;
            pages_fetched += 1;
            let count = items.len();
            let hit_known = stop_at_known
                && items
                    .iter()
                    .any(|item| known_urls.contains(&item.id.to_string()));
            fetched.extend(
                items
                    .into_iter()
                    .filter(|item| include_videos || !item.is_video()),
            );
            if count < MEDIA_PAGE_SIZE {
                complete = true;
                break;
            }
            if hit_known {
                break;
            }
        }
        let depth = if complete {
            i32::MAX
        } else if stop_at_known {
            known_depth
        } else {
            i32::try_from(pages_fetched).unwrap_or(i32::MAX)
        };
        let mut chapters: Vec<SChapter> = fetched
            .iter()
            .map(|item| item.to_chapter(slug, depth, include_videos))
            .collect();
        chapters.extend(known_chapters);
        let mut seen = HashSet::new();
        chapters.retain(|ch| seen.insert(ch.url.clone()));
        chapters.sort_by_key(|ch| std::cmp::Reverse(ch.date_upload));
        Ok(chapters)
    }

    async fn fetch_entry_image(
        &self,
        creator: &str,
        kind: &str,
        id: &str,
        thumbnail: bool,
    ) -> Result<Option<String>, SourceError> {
        let html = self
            .get_html(&format!("{BASE_URL}/{creator}/{kind}/{id}"))
            .await?;
        Ok(parse_entry_image(&html, id, thumbnail))
    }

    fn slug_from_url(url: &Url) -> Option<String> {
        let host = url
            .host_str()?
            .strip_prefix("www.")
            .unwrap_or(url.host_str()?);
        if host != "hotleak.vip" {
            return None;
        }
        let seg = url.path_segments()?.find(|s| !s.is_empty())?;
        (!is_reserved(seg)).then(|| seg.to_owned())
    }

    async fn fetch_binary(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Hotleak {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let guard = self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(guard.to_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut guard = self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.apply(position, value);
        Ok(guard.to_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_creators(&format!("{BASE_URL}/hot?page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_latest(&format!("{BASE_URL}/photos?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::base_url()?
            .join("/search")
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut()
            .append_pair("search", query.trim())
            .append_pair("page", &page.to_string());
        self.fetch_creators(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let updated_manga = if fetch_details {
            self.fetch_details(&slug).await?.unwrap_or(manga)
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&slug, chapters).await?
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
        let manga_url = manga.map(|item| format!("{BASE_URL}/{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| {
                let url = match (memo_str(ch, MEMO_CREATOR), memo_str(ch, MEMO_KIND)) {
                    (Some(creator), Some(kind)) => {
                        format!("{BASE_URL}/{creator}/{kind}/{}", ch.url)
                    }
                    _ => BASE_URL.to_owned(),
                };
                Some(url)
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(creator) = memo_str(chapter, MEMO_CREATOR) else {
            return Ok(Vec::new());
        };
        let Some(kind) = memo_str(chapter, MEMO_KIND) else {
            return Ok(Vec::new());
        };
        let low_res = self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .low_res;
        let cached = if low_res {
            memo_str(chapter, MEMO_THUMB)
        } else {
            memo_str(chapter, MEMO_IMAGE)
        };
        let image = match cached {
            Some(url) => url.to_owned(),
            None => match self
                .fetch_entry_image(creator, kind, &chapter.url, low_res)
                .await?
            {
                Some(url) => url,
                None => return Ok(Vec::new()),
            },
        };
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::NotFound)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::NotFound)?;
        self.fetch_binary(url).await
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_binary(url).await
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|parsed| Self::slug_from_url(&parsed).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|_err| SourceError::NotFound)?;
        let slug = Self::slug_from_url(&parsed).ok_or(SourceError::NotFound)?;
        let manga = self
            .fetch_details(&slug)
            .await?
            .ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
