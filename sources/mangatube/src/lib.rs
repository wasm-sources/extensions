mod challenge;
mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use url::Url;

use crate::dto::{
    ChapterDetailsResponse, LatestUpdatesResponse, MangaChaptersResponse, MangaDetailsResponse,
    QuickSearchResponse, TopMangaResponse,
};

const NAME: &str = "Manga Tube";
const BASE: &str = "https://manga-tube.me";
const ID: i64 = 6_851_437_974_515_624_757;
const LATEST_PAGE_SIZE: i32 = 40;

pub struct MangaTube {
    info: SourceInfo,
    net: Net,
    bootstrapped: AtomicBool,
}

fn parse_json<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_slice(&response.body).map_err(|error| SourceError::Other(error.to_string()))
}

fn slug_and_id(chapter_url: &str) -> Result<(String, String), SourceError> {
    let full = format!("{BASE}{chapter_url}");
    let parsed = Url::parse(&full).map_err(|error| SourceError::Other(error.to_string()))?;
    let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
    let (slug, id) = if segments.first().copied() == Some("api") {
        (segments.get(2).copied(), segments.get(4).copied())
    } else {
        (segments.get(1).copied(), segments.get(3).copied())
    };
    match (slug, id) {
        (Some(slug), Some(id)) if !slug.is_empty() && !id.is_empty() => {
            Ok((slug.to_owned(), id.to_owned()))
        }
        _ => Err(SourceError::Other(format!(
            "invalid chapter url: {chapter_url}"
        ))),
    }
}

fn series_slug(url: &Url) -> Option<String> {
    if url.host_str() != Some("manga-tube.me") {
        return None;
    }
    let mut segments = url.path_segments()?;
    if segments.next() != Some("series") {
        return None;
    }
    segments
        .next()
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
}

impl MangaTube {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: ID,
                name: NAME.into(),
                lang: "de".into(),
                display_name: format!("{NAME} (DE)"),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            bootstrapped: AtomicBool::new(false),
        }
    }

    async fn api_get(
        &self,
        url: String,
        use_manga_slug: bool,
        referer: Option<String>,
    ) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) && !self.bootstrapped.swap(true, Ordering::AcqRel) {
            challenge::bootstrap(&self.net, BASE).await?;
        }
        let mut request = Request::get(url).header("Accept", "application/json");
        if use_manga_slug {
            request = request.header("Use-Parameter", "manga_slug");
        }
        if let Some(referer) = referer {
            request = request.header("Referer", referer);
        }
        challenge::send_with_challenge(&self.net, BASE, request)
            .await?
            .success()
    }

    async fn fetch_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let response = self
            .api_get(
                format!("{BASE}/api/manga/{slug}"),
                true,
                Some(format!("{BASE}/series/{slug}")),
            )
            .await?;
        Ok(parse_json::<MangaDetailsResponse>(&response)?.into_smanga())
    }
}

#[async_trait]
impl Source for MangaTube {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .api_get(format!("{BASE}/api/home/top-manga"), false, None)
            .await?;
        Ok(MangasPage {
            mangas: parse_json::<TopMangaResponse>(&response)?.into_mangas(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = page.saturating_sub(1).saturating_mul(LATEST_PAGE_SIZE);
        let response = self
            .api_get(
                format!("{BASE}/api/home/updates?offset={offset}"),
                false,
                None,
            )
            .await?;
        Ok(MangasPage {
            mangas: parse_json::<LatestUpdatesResponse>(&response)?.into_mangas(),
            has_next_page: offset < LATEST_PAGE_SIZE * 2,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE}/api/manga/quick-search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("query", query);
        let response = self.api_get(url.into(), false, None).await?;
        Ok(MangasPage {
            mangas: parse_json::<QuickSearchResponse>(&response)?.into_mangas(),
            has_next_page: false,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let manga = if fetch_details {
            self.fetch_details(&slug).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let response = self
                .api_get(
                    format!("{BASE}/api/manga/{slug}/chapters"),
                    true,
                    Some(format!("{BASE}/series/{slug}")),
                )
                .await?;
            parse_json::<MangaChaptersResponse>(&response)?.into_chapters(&slug)
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                slug_and_id(&chapter.url)
                    .ok()
                    .map(|(slug, id)| format!("{BASE}/series/{slug}/read/{id}/1"))
            })
            .collect();
        Ok((
            manga.map(|item| format!("{BASE}{}", item.url)),
            chapter_urls,
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url)
            .ok()
            .and_then(|parsed| series_slug(&parsed))
            .is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let slug = Url::parse(url)
            .ok()
            .and_then(|parsed| series_slug(&parsed))
            .ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga: self.fetch_details(&slug).await?,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, id) = slug_and_id(&chapter.url)?;
        let response = self
            .api_get(
                format!("{BASE}/api/manga/{slug}/chapter/{id}"),
                true,
                Some(format!("{BASE}/series/{slug}")),
            )
            .await?;
        let mut pages = parse_json::<ChapterDetailsResponse>(&response)?.into_pages();
        pages.sort_by_key(|page| page.page);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
