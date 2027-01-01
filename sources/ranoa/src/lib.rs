mod flight;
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

use crate::parse::{
    parse_catalog, parse_chapters, parse_details, parse_reader_pages, work_to_manga,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.ranoa.lat";
const SOURCE_ID: i64 = 2_991_182_735_828_713_279;

pub struct Ranoa {
    info: SourceInfo,
    net: Net,
}

impl Ranoa {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Ranoa ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Ranoa".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn catalog_url(key: Option<&str>) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/manga"))
            .map_err(|error| SourceError::Other(format!("invalid catalog url: {error}")))?;
        if let Some(key) = key {
            url.query_pairs_mut().append_pair("obra", key);
        }
        Ok(url.into())
    }

    async fn get_payloads(&self, url: &str) -> Result<flight::Payloads, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(flight::extract(&Html::parse_document(&response.text())))
    }

    async fn get_works(&self, key: Option<&str>) -> Result<Vec<parse::WorkDto>, SourceError> {
        let payloads = self.get_payloads(&Self::catalog_url(key)?).await?;
        parse_catalog(&payloads)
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
impl Source for Ranoa {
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
        let works = self.get_works(None).await?;
        Ok(MangasPage {
            mangas: works.iter().map(work_to_manga).collect(),
            has_next_page: false,
        })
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
        let needle = query.trim().to_lowercase();
        let works = self.get_works(None).await?;
        let mangas = works
            .iter()
            .filter(|work| work.titulo().to_lowercase().contains(&needle))
            .map(work_to_manga)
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
        let response = self
            .net
            .send(Request::get(Self::catalog_url(Some(&manga.url))?))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let payloads = flight::extract(&doc);
        let works = parse_catalog(&payloads)?;
        let work = works
            .iter()
            .find(|work| work.key() == manga.url)
            .ok_or_else(|| {
                SourceError::Other(
                    "Collection contains no element matching the predicate.".to_owned(),
                )
            })?;
        let mut details = parse_details(work, &doc);
        details.initialized = true;
        let chapters = parse_chapters(work)?;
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
        let manga_url = manga
            .map(|manga| Self::catalog_url(Some(&manga.url)))
            .transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let payloads = self
            .get_payloads(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        parse_reader_pages(&payloads)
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
    fn flight_payloads_are_parsed_and_found() {
        let push = serde_json::json!([
            1,
            "1:{\"obras\":[{\"key\":\"a\"}]}
2:\"$1\""
        ]);
        let html = format!("<script>self.__next_f.push({push})</script>");
        let doc = Html::parse_document(&html);
        let payloads = flight::extract(&doc);
        let found = payloads.find(&|map| map.contains_key("obras"));
        assert_eq!(
            found
                .as_ref()
                .and_then(|value| value.get("obras"))
                .and_then(|obras| obras.get(0))
                .and_then(|work| work.get("key"))
                .and_then(serde_json::Value::as_str),
            Some("a")
        );
    }

    #[test]
    fn catalog_urls_encode_the_work_key() {
        assert_eq!(
            Ranoa::catalog_url(Some("m-t")).ok().as_deref(),
            Some("https://www.ranoa.lat/manga?obra=m-t")
        );
        assert_eq!(
            Ranoa::catalog_url(Some("/zzzz-missing")).ok().as_deref(),
            Some("https://www.ranoa.lat/manga?obra=%2Fzzzz-missing")
        );
        assert_eq!(
            Ranoa::catalog_url(None).ok().as_deref(),
            Some("https://www.ranoa.lat/manga")
        );
    }
}
