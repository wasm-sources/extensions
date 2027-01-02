use std::sync::Arc;

mod dto;
mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, Request,
    SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, nextjs};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterListDto, ReaderDto};

const BASE_URL: &str = "https://palscans.org";

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct PalScans {
    info: SourceInfo,
    lang: &'static str,
    net: Net,
    _clock: Clock,
}

impl PalScans {
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let (lang, id) = match lang {
            "de" => ("de", 7_153_625_863_349_975_096),
            "pt-BR" => ("pt-BR", 3_421_343_262_785_778_637),
            _ => ("en", 7_143_838_905_936_492_333),
        };
        Self {
            info: SourceInfo {
                id,
                name: "PALScans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("PALScans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang,
            net,
            _clock: clock,
        }
    }

    fn chapter_label(&self) -> &'static str {
        match self.lang {
            "de" => "Kapitel",
            "pt-BR" => "Cap\u{ed}tulo",
            _ => "Chapter",
        }
    }

    fn info_labels(&self) -> (&'static str, &'static str, &'static str) {
        match self.lang {
            "de" => ("\u{dc}bersetzung", "Scanlation", "Erschienen"),
            "pt-BR" => ("Tradu\u{e7}\u{e3}o", "Scanlation", "Lan\u{e7}amento"),
            _ => ("Translator", "Scanlation", "Released"),
        }
    }

    fn localized_url(&self, path: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segs.push("series");
            for part in path.split('/') {
                segs.push(part);
            }
        }
        url.query_pairs_mut().append_pair("lang", self.lang);
        Ok(url.to_string())
    }

    async fn search_with_default(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        default_sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        if query.is_empty() {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
                .push("browse");
            filters::apply_filters(&mut url, filters, default_sort);
        } else {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
                .push("search");
            url.query_pairs_mut().append_pair("q", query);
        }
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let base = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        parse::parse_listing(&response.text(), &base, page)
    }

    async fn by_url(&self, raw: &str) -> Result<MangasPage, SourceError> {
        let Ok(url) = Url::parse(raw) else {
            return Ok(MangasPage::default());
        };
        if url.host_str() != Some("palscans.org") {
            return Ok(MangasPage::default());
        }
        let segments: Vec<_> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("series") {
            return Ok(MangasPage::default());
        }
        let url_lang = url
            .query_pairs()
            .find_map(|(k, v)| (k == "lang").then(|| v.into_owned()));
        if url_lang.as_deref().unwrap_or(self.lang) != self.lang {
            return Ok(MangasPage::default());
        }
        let Some(slug) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(MangasPage::default());
        };
        let series_url = self.localized_url(slug)?;
        let response = self.net.send(Request::get(&series_url)).await?.success()?;
        let base = Url::parse(&series_url).map_err(|err| SourceError::Other(err.to_string()))?;
        let mut manga = parse::parse_details(&response.text(), &base, slug, self.info_labels())?;
        manga.initialized = true;
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }

    pub async fn related_mangas(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let series_url = self.localized_url(&manga.url)?;
        let response = self.net.send(Request::get(&series_url)).await?.success()?;
        let base = Url::parse(&series_url).map_err(|err| SourceError::Other(err.to_string()))?;
        parse::parse_related(&response.text(), &base)
    }
}

#[async_trait]
impl Source for PalScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_default(page, "", &[], "popular").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_default(page, "", &[], "latest").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(raw) = query.strip_prefix("url:") {
            return self.by_url(raw).await;
        }
        self.search_with_default(page, query, filters, "popular")
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_url = self.localized_url(&manga.url)?;
        let response = self.net.send(Request::get(&series_url)).await?.success()?;
        let base = Url::parse(&series_url).map_err(|err| SourceError::Other(err.to_string()))?;
        let content_type = response.header("content-type").unwrap_or("text/html");
        let chapter_list: ChapterListDto = nextjs::extract(content_type, &response.body, |val| {
            matches!(
                val,
                Value::Object(map)
                    if map.contains_key("seriesSlug")
                        && matches!(map.get("chapters"), Some(Value::Array(_)))
            )
        })?;
        let mut details =
            parse::parse_details(&response.text(), &base, &manga.url, self.info_labels())?;
        details.initialized = true;
        let chapters = chapter_list.to_schapters(self.lang, self.chapter_label());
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
        let manga_url = manga.map(|m| self.localized_url(&m.url)).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|ch| self.localized_url(&ch.url).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.localized_url(&chapter.url)?;
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let content_type = response.header("content-type").unwrap_or("text/html");
        let reader: ReaderDto = nextjs::extract(content_type, &response.body, |val| {
            matches!(
                val,
                Value::Object(map) if map.contains_key("chapter") && map.contains_key("pages")
            )
        })?;
        let base = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        reader
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| {
                let resolved = base
                    .join(&page.url)
                    .map_err(|err| SourceError::Other(err.to_string()))?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(0),
                    url: String::new(),
                    image_url: Some(resolved.to_string()),
                    music_key: None,
                })
            })
            .collect()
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
