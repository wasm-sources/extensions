mod languages;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::parse::Document;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.dragonball-multiverse.com";
const NAME: &str = "Dragon Ball Multiverse";

pub struct Dragonballmultiverse {
    info: SourceInfo,
    net: Net,
    internal_lang: &'static str,
}

impl Dragonballmultiverse {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (name, public_lang) = if lang == "fr_PA" {
            ("Dragon Ball Multiverse Parody", "fr")
        } else {
            (NAME, lang)
        };
        Self {
            info: SourceInfo {
                id: languages::source_id(lang).unwrap_or(0),
                name: name.to_owned(),
                lang: public_lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{name} ({})", public_lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            internal_lang: languages::internal_lang(lang),
        }
    }

    async fn fetch_document(&self, url: String) -> Result<Document, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Document::parse(&response.text(), &response.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn image_url_from_page(&self, page_url: &str) -> Result<String, SourceError> {
        let document = self.fetch_document(page_url.to_owned()).await?;
        let layout = parse::image_layout(&document)?;
        if layout.layout.balloons.is_empty() {
            return Ok(layout.raw_url);
        }
        let json = serde_json::to_string(&layout.layout)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(format!("{}#{json}", layout.raw_url))
    }
}

#[async_trait]
impl Source for Dragonballmultiverse {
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
        let document = self
            .fetch_document(format!("{BASE_URL}/{}/read.html", self.internal_lang))
            .await?;
        Ok(MangasPage {
            mangas: parse::popular(&document)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let document = self
            .fetch_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga,
            chapters: parse::chapters(&document)?,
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
        let document = self
            .fetch_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        parse::pages(&document)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        self.image_url_from_page(&page.url).await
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
            .fetch_to_file(url.split('#').next().unwrap_or(&url))
            .await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_languages_follow_the_site_codes() {
        assert_eq!(languages::internal_lang("ja"), "jp");
        assert_eq!(languages::internal_lang("pt-BR"), "pt_BR");
        assert_eq!(languages::internal_lang("en"), "en");
    }
}
