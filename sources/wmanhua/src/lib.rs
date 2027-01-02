#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChaptersDto, MANGA_ID, TagDto};
use crate::filters::{apply_filters, build_filters};
use crate::parse::{parse_manga_details, parse_page_list, parse_popular, parse_search, parse_tags};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.wmanhua.com";
const SOURCE_ID: i64 = 6_546_798_289_069_284_731;

pub struct WManhua {
    info: SourceInfo,
    net: Net,
    _clock: Clock,
    tags: Mutex<Option<Vec<TagDto>>>,
}

impl WManhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "W漫画".to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: "W漫画 (ZH)".to_owned(),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            _clock: clock,
            tags: Mutex::new(None),
        }
    }

    fn cached_tags(&self) -> Option<Vec<TagDto>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
    }

    async fn preload_tags(&self) -> Result<(), SourceError> {
        let html = self.get_text(format!("{BASE_URL}/sort")).await?;
        let tags = parse_tags(&html)?;
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(tags);
        }
        Ok(())
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        String::from_utf8(response.body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_list(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        include_order: bool,
    ) -> Result<MangasPage, SourceError> {
        let mut url = if query.trim().is_empty() {
            let mut u = Url::parse(&format!("{BASE_URL}/sort"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let cached = self.cached_tags();
            let params = apply_filters(filters, cached.as_deref(), include_order);
            let mut pairs = u.query_pairs_mut();
            for (key, value) in &params {
                pairs.append_pair(key, value);
            }
            drop(pairs);
            u
        } else {
            let mut u = Url::parse(&format!("{BASE_URL}/search"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            u.query_pairs_mut().append_pair("query", query);
            u
        };
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let html = self.get_text(url.to_string()).await?;
        parse_search(&html)
    }

    async fn fetch_details(&self, id: &str) -> Result<(SManga, Vec<SManga>), SourceError> {
        let html = self.get_text(format!("{BASE_URL}/comic/{id}.html")).await?;
        parse_manga_details(&html, id)
    }

    async fn fetch_chapters(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let request = Request {
            method: "POST".to_owned(),
            url: format!("{BASE_URL}/comic/{id}"),
            headers: vec![("Referer".to_owned(), format!("{BASE_URL}/comic/{id}.html"))],
            body: Some(Vec::new()),
        };
        let response = self.net.send(request).await?.success()?;
        let dto: ChaptersDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.into_schapter_list())
    }
}

fn chapter_manga_id(chapter: &SChapter) -> Result<String, SourceError> {
    let val = chapter
        .memo
        .get(MANGA_ID)
        .ok_or_else(|| SourceError::Other("missing mangaId".to_owned()))?;
    if let Some(text) = val.as_str() {
        return Ok(text.to_owned());
    }
    if let Some(num) = val.as_i64() {
        return Ok(num.to_string());
    }
    Err(SourceError::Other("invalid mangaId".to_owned()))
}

fn comic_id_from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let base = Url::parse(BASE_URL).ok()?;
    if parsed.host_str() != base.host_str() {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
    let first = segments.first().copied()?;
    if first != "comic" && first != "chapter" {
        return None;
    }
    let second = segments.get(1).copied()?;
    let digits: String = second.chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty()).then_some(digits)
}

#[async_trait]
impl Source for WManhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_tags();
        if cached.is_none() {
            let _preloaded = self.preload_tags().await;
        }
        Ok(build_filters(cached.as_deref()))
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let html = self.get_text(format!("{BASE_URL}/hot")).await?;
        parse_popular(&html)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list(page, "", &[], false).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_list(page, query, filters, true).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.clone();
        let (updated_manga, related) = if details {
            let (parsed, rel) = self.fetch_details(&id).await?;
            (parsed, Some(rel))
        } else {
            (manga, None)
        };
        let updated_chapters = if chapters_requested {
            self.fetch_chapters(&id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/comic/{}.html", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let manga_id = chapter_manga_id(chapter)?;
                Ok(Some(format!(
                    "{BASE_URL}/chapter/{manga_id}-{}.html",
                    chapter.url
                )))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = chapter_manga_id(chapter)?;
        let url = format!("{BASE_URL}/chapter/{manga_id}-{}.html", chapter.url);
        let html = self.get_text(url).await?;
        parse_page_list(&html)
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(comic_id_from_url(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Some(id) = comic_id_from_url(url) else {
            return Err(SourceError::NotFound);
        };
        let (manga, _) = self.fetch_details(&id).await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
