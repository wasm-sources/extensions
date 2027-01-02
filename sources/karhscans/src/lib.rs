use std::sync::Arc;

mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::LazyLock;

use async_trait::async_trait;
use ext_common::Net;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, Request,
    SChapter, SManga, Source, SourceError, SourceInfo,
};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterDto, DataDto, LatestChapterDto, ListDto, MangaDto, PageDto};

const BASE_URL: &str = "https://karh.org";

static CHAPTERS_SEL: LazyLock<Selector> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "compile-time constant CSS selector")]
    Selector::parse("#mangaChaptersSection").unwrap()
});

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct KarhScans {
    info: SourceInfo,
    lang: &'static str,
    net: Net,
    _clock: Clock,
}

impl KarhScans {
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let (lang, id) = match lang {
            "ar" => ("ar", 895_722_086_309_547_224),
            _ => ("en", 5_148_381_288_559_705_053),
        };
        Self {
            info: SourceInfo {
                id,
                name: "Karh Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Karh Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(format!("{BASE_URL}/{lang}")),
            },
            lang,
            net,
            _clock: clock,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        serde_json::from_slice(&response.body).map_err(|err| SourceError::Other(err.to_string()))
    }

    fn site_url(&self, slug: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(self.lang)
            .push(slug);
        Ok(url)
    }

    fn api_url(path: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push("api")
            .push(path);
        Ok(url)
    }

    async fn manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let mut url = Self::api_url("manga")?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(id);
        let dto: DataDto<MangaDto> = self.get_json(url).await?;
        Ok(dto.data.to_smanga(BASE_URL, self.lang))
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let slug = manga
            .memo
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let mut chapters = Vec::new();
        let mut page = 1_i32;
        loop {
            let mut url = Self::api_url("manga")?;
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
                .push(&manga.url)
                .push("chapters");
            url.query_pairs_mut()
                .append_pair("sort", "newest")
                .append_pair("page", &page.to_string())
                .append_pair("limit", "100");
            let result: ListDto<ChapterDto> = self.get_json(url).await?;
            chapters.extend(result.data.iter().map(|ch| ch.to_schapter(slug, self.lang)));
            if !result.pagination.has_next {
                break;
            }
            page += 1;
        }
        Ok(chapters)
    }

    async fn by_url(&self, raw: &str) -> Result<MangasPage, SourceError> {
        let Ok(url) = Url::parse(raw) else {
            return Ok(MangasPage::default());
        };
        if url.host_str() != Some("karh.org") {
            return Ok(MangasPage::default());
        }
        let segments: Vec<_> = url.path_segments().map_or_default(Iterator::collect);
        let (Some(&first), Some(&slug)) = (segments.first(), segments.get(1)) else {
            return Ok(MangasPage::default());
        };
        if first != self.lang {
            return Ok(MangasPage::default());
        }
        let manga_url = self.site_url(slug)?;
        let response = self
            .net
            .send(Request::get(manga_url.as_str()))
            .await?
            .success()?;
        let id = {
            let doc = Html::parse_document(&response.text());
            doc.select(&CHAPTERS_SEL)
                .next()
                .and_then(|el| el.value().attr("data-manga-id"))
                .map(str::to_owned)
        };
        let Some(id) = id else {
            return Ok(MangasPage::default());
        };
        let mut manga = self.manga_details(&id).await?;
        manga.initialized = true;
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }
}

#[async_trait]
impl Source for KarhScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Self::api_url("chapters")?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("limit", "100");
        let result: ListDto<LatestChapterDto> = self.get_json(url).await?;
        let mut seen = HashSet::new();
        let mangas = result
            .data
            .into_iter()
            .filter(|ch| ch.manga_content_locale == self.lang)
            .filter(|ch| seen.insert(ch.manga_id.clone()))
            .map(|ch| ch.to_smanga(BASE_URL))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(raw) = query.strip_prefix("url:") {
            return self.by_url(raw).await;
        }
        let mut url = Self::api_url("manga")?;
        url.query_pairs_mut()
            .append_pair("contentLocale", self.lang)
            .append_pair("search", query)
            .append_pair("page", &page.to_string())
            .append_pair("limit", "100");
        let result: ListDto<MangaDto> = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: result
                .data
                .iter()
                .map(|m| m.to_smanga(BASE_URL, self.lang))
                .collect(),
            has_next_page: result.pagination.has_next,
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
        let updated_manga = if fetch_details {
            let mut details = self.manga_details(&manga.url).await?;
            details.initialized = true;
            details
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.chapter_list(&manga).await?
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
        let manga_url = match manga {
            Some(m) => {
                let slug = m
                    .memo
                    .get("slug")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                Some(self.site_url(slug)?.to_string())
            }
            None => None,
        };
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let ch_slug = chapter
                .memo
                .get("slug")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let ch_num = chapter
                .memo
                .get("number")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let mut url = self.site_url(ch_slug)?;
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
                .push(ch_num);
            chapter_urls.push(Some(url.to_string()));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut url = Self::api_url("chapters")?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(&chapter.url)
            .push("pages");
        let dto: DataDto<Vec<PageDto>> = self.get_json(url).await?;
        Ok(dto
            .data
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{}", page.image_url)),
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
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
