#[cfg(target_arch = "wasm32")]
mod wasm;
mod works;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::works::{WORKS, Work};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://coda-cj.jp";
const VIEWER_PREFIX: &str = "/closed-sp/manga-sp-viewer-";
const VIEWER_SUFFIX: &str = ".html";

pub struct Coda {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Coda {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = match lang {
            "ja" => 5_227_130_946_707_289_719,
            "en" => 8_095_432_978_075_808_698,
            "zh" => 8_219_519_613_124_175_514,
            _ => 0,
        };
        Self {
            info: SourceInfo {
                id,
                name: "CODA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("CODA ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(format!("{BASE_URL}/closed.html")),
            },
            net,
            _now: now,
        }
    }

    fn site_lang(&self) -> &str {
        if self.info.lang == "zh" {
            "cn"
        } else {
            &self.info.lang
        }
    }

    fn viewer_url(&self, id: &str) -> String {
        format!(
            "{BASE_URL}{VIEWER_PREFIX}{id}{VIEWER_SUFFIX}?lang={}",
            self.site_lang()
        )
    }

    fn work_for_url(&self, url: &Url) -> Option<&'static Work> {
        if url.host_str() != Some("coda-cj.jp") {
            return None;
        }
        let lang_param = url
            .query_pairs()
            .find(|(k, _)| k == "lang")
            .map_or_else(|| "ja".to_owned(), |(_, v)| v.into_owned());
        if lang_param != self.site_lang() {
            return None;
        }
        let id = url
            .path()
            .strip_prefix(VIEWER_PREFIX)?
            .strip_suffix(VIEWER_SUFFIX)?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        WORKS.iter().find(|work| work.id == id)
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
impl Source for Coda {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let mangas = WORKS
            .iter()
            .map(|work| work.to_manga(BASE_URL, &self.info.lang))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other("latest is not supported".to_owned()))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mangas = WORKS
            .iter()
            .filter(|work| work.matches(query))
            .map(|work| work.to_manga(BASE_URL, &self.info.lang))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let work = WORKS
            .iter()
            .find(|work| work.id == manga.url)
            .ok_or_else(|| SourceError::Other("work not found".to_owned()))?;
        Ok(MangaUpdate {
            manga: work.to_manga(BASE_URL, &self.info.lang),
            chapters: vec![SChapter {
                url: manga.url,
                name: "Chapter".to_owned(),
                chapter_number: -1.0,
                number: Some("nan".to_owned()),
                ..Default::default()
            }],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.viewer_url(&item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.viewer_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let work = WORKS
            .iter()
            .find(|work| work.id == chapter.url)
            .ok_or_else(|| SourceError::Other("work not found".to_owned()))?;
        let suffix = if self.info.lang == "ja" {
            String::new()
        } else {
            format!("_{}", self.site_lang())
        };
        let pages = (0..work.page_count)
            .map(|index| {
                let page_num = index + 1;
                Page {
                    index: i32::try_from(index).unwrap_or(0),
                    url: String::new(),
                    image_url: Some(format!(
                        "{BASE_URL}/closed-assets/img/manga{}_{page_num}{suffix}.jpg",
                        chapter.url
                    )),
                    music_key: None,
                }
            })
            .collect();
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::NotFound)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .as_deref()
            .ok_or_else(|| SourceError::Other("work not found".to_owned()))?;
        self.fetch_binary(url).await
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_binary(url).await
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|parsed| self.work_for_url(&parsed).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|_err| SourceError::NotFound)?;
        let work = self
            .work_for_url(&parsed)
            .ok_or_else(|| SourceError::Other("work not found".to_owned()))?;
        Ok(ResolvedResource::Manga {
            manga: work.to_manga(BASE_URL, &self.info.lang),
            chapter: None,
        })
    }
}
