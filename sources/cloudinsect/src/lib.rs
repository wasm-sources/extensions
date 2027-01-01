#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{body_base, request_url};
use crate::parse::{parse_chapters, parse_manga, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cloudinsect.com";
const NAME: &str = "CloudInsect";

pub struct Cloudinsect {
    info: SourceInfo,
    lang: String,
    net: Net,
    _now: Clock,
}

impl Cloudinsect {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
            _now: now,
        }
    }

    fn data_attr(&self) -> String {
        format!("data-{}", self.lang.to_lowercase())
    }

    fn site_lang(&self) -> String {
        self.lang.replace('-', "")
    }

    async fn document_text(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(request_url(url)))
            .await?
            .success()?;
        let body = response.text();
        let base = body_base(&body, &response.url)?;
        Ok((body, base))
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(request_url(url)))
            .await?
            .success()?
            .into_fetched())
    }
}

fn source_id(lang: &str) -> i64 {
    match lang {
        "en" => 2_636_590_127_264_722_226,
        "fr" => 4_865_216_530_221_384_166,
        "zh" => 2_427_108_159_055_219_287,
        "zh-Hant" => 7_128_684_306_696_478_048,
        "ja" => 301_672_750_970_058_616,
        "ko" => 2_593_529_211_897_561_998,
        "pt-BR" => 9_082_824_202_638_278_554,
        "ru" => 2_298_694_533_211_369_251,
        "es" => 5_505_799_999_599_764_017,
        "ar" => 6_134_198_763_572_776_095,
        _ => 0,
    }
}

#[async_trait]
impl Source for Cloudinsect {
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
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (body, _) = self.document_text(BASE_URL).await?;
        Ok(MangasPage {
            mangas: vec![parse_manga(&body, BASE_URL, &self.data_attr())?],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let popular = self.popular(page).await?;
        let needle = query.to_lowercase();
        let mangas = popular
            .mangas
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: popular.has_next_page,
        })
    }

    async fn manga_update(
        &self,
        _manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (body, base) = self.document_text(BASE_URL).await?;
        let data_attr = self.data_attr();
        Ok(MangaUpdate {
            manga: parse_manga(&body, BASE_URL, &data_attr)?,
            chapters: parse_chapters(&body, &base, &data_attr)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (body, base) = self
            .document_text(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        parse_pages(&body, &base, &self.site_lang(), &self.data_attr())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        Ok(page.image_url.clone().unwrap_or_default())
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch(&url).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}
