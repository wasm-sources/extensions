mod html;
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
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::base_url_of;
use crate::parse::{
    chapter_url, manga_url, parse_chapters, parse_details, parse_manga_list, parse_page_list,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://vgperson.com";
const HOME_URL: &str = "https://vgperson.com/other/mangaviewer.php";
const SOURCE_ID: i64 = 8_735_588_151_075_137_817;

pub struct Vgperson {
    info: SourceInfo,
    net: Net,
}

impl Vgperson {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("vgperson ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "vgperson".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(HOME_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn fetch_popular(&self) -> Result<MangasPage, SourceError> {
        let (doc, _base) = self.get_doc(HOME_URL).await?;
        parse_manga_list(&doc)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Vgperson {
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
        self.fetch_popular().await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let mangas = self
            .fetch_popular()
            .await?
            .mangas
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&needle)
            })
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
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _base) = self.get_doc(&manga_url(HOME_URL, &manga)).await?;
        let mut updated = parse_details(&doc)?;
        updated.url.clone_from(&manga.url);
        updated.initialized = true;
        let chapters = parse_chapters(&doc, HOME_URL)?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| manga_url(HOME_URL, manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(HOME_URL, chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter_url(HOME_URL, chapter)).await?;
        parse_page_list(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
        let fetched = self.fetch_to_file(&url).await?;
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
    fn manga_and_chapter_urls_join_the_viewer_page() {
        let manga = SManga {
            url: "?m=1".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            manga_url(HOME_URL, &manga),
            "https://vgperson.com/other/mangaviewer.php?m=1"
        );
        let chapter = SChapter {
            url: "?m=1&c=35".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(HOME_URL, &chapter),
            "https://vgperson.com/other/mangaviewer.php?m=1&c=35"
        );
    }

    #[test]
    fn covers_are_known_for_a_few_titles() {
        assert_eq!(
            crate::parse::get_cover("Three Days of Happiness").as_deref(),
            Some("https://i.imgur.com/kL5dvnp.jpg")
        );
        assert_eq!(crate::parse::get_cover("Something else"), None);
    }
}
