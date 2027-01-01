mod dto;
mod filters;
mod html;
mod markdown;
mod parse;
mod settings;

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

use crate::dto::{CatalogMore, Verification, VerificationResult};
use crate::filters::{
    SORT_POSITION, SORT_VALUES, STATUS_POSITION, STATUS_VALUES, TYPE_POSITION, TYPE_VALUES,
};
use crate::html::doc_base_url;
use crate::parse::{parse_catalog, parse_chapters, parse_details, parse_pages, parse_trending};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 1_390_978_553_596_884_683;
const PAGE_SIZE: i32 = 24;

pub struct Comicaso {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    settings: Settings,
}

impl Comicaso {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let base_url = Settings::new().base_url();
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Comicaso".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Comicaso ({})", lang.to_uppercase()),
                base_url: Some(base_url.clone()),
                home_url: Some(base_url),
            },
            net,
            _now: now,
            settings: Settings::new(),
        }
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url);
        Ok((doc, base))
    }

    fn catalog_url(
        &self,
        page: i32,
        query: &str,
        changes: Option<&[FilterChange]>,
    ) -> Result<String, SourceError> {
        let base = self.settings.base_url();
        let mut url = Url::parse(&format!("{base}/api/catalog-more"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut params = url.query_pairs_mut();
            params.append_pair("view", "browse");
            params.append_pair("scope", &self.settings.scope());
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                params.append_pair("q", trimmed);
            }
            if let Some(changes) = changes {
                if let Some(value) = crate::filters::selected(changes, TYPE_POSITION, TYPE_VALUES) {
                    params.append_pair("type", value);
                }
                if let Some(value) =
                    crate::filters::selected(changes, STATUS_POSITION, STATUS_VALUES)
                {
                    params.append_pair("status", value);
                }
                if let Some(value) = crate::filters::selected(changes, SORT_POSITION, SORT_VALUES) {
                    params.append_pair("sort", value);
                }
            }
            params.append_pair("offset", &(PAGE_SIZE * (page - 1)).to_string());
        }
        Ok(url.into())
    }

    async fn catalog(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let response = response.success()?;
        let catalog: CatalogMore = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let base = self.settings.base_url();
        let doc = Html::parse_document(&catalog.html);
        let mangas = parse_catalog(&doc, &base, false)?;
        Ok(MangasPage {
            mangas,
            has_next_page: catalog.has_more,
        })
    }

    fn manga_web_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.settings.base_url(), manga.url)
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.settings.base_url(), chapter.url)
    }

    async fn verify(&self, token: &str, csrf: &str) -> Result<bool, SourceError> {
        let body = serde_json::to_vec(&Verification {
            token,
            elapsed_ms: 1200,
            moves: 8,
            progress: 1,
        })
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(
            format!("{}/api/detail-verification", self.settings.base_url()),
            body,
        )
        .header("Content-Type", "application/json")
        .header("X-CSRF-Token", csrf);
        let response = self.net.send(request).await?;
        let response = response.success()?;
        let result: VerificationResult = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(result.ok == Some(true))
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

fn track_credentials(doc: &Html) -> Result<Option<(String, String)>, SourceError> {
    let selector = crate::html::parse_selector("[data-detail-track]")?;
    Ok(doc.select(&selector).next().map(|track| {
        (
            track.attr("data-token").unwrap_or_default().to_owned(),
            track.attr("data-csrf").unwrap_or_default().to_owned(),
        )
    }))
}

fn to_pages(urls: Vec<String>) -> Vec<Page> {
    urls.into_iter()
        .enumerate()
        .map(|(index, image_url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        })
        .collect()
}

#[async_trait]
impl Source for Comicaso {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/?scope={}&period=all",
            self.settings.base_url(),
            self.settings.scope()
        );
        let (doc, base) = self.fetch_doc(&url).await?;
        Ok(MangasPage {
            mangas: parse_trending(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.catalog_url(page, "", None)?;
        self.catalog(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.catalog_url(page, query, Some(filters))?;
        self.catalog(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_doc(&self.manga_web_url(&manga)).await?;
        let mut details = parse_details(&doc, &base, &manga.url)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| self.manga_web_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = self.chapter_web_url(chapter);
        let (credentials, base) = {
            let (doc, base) = self.fetch_doc(&chapter_url).await?;
            let credentials = track_credentials(&doc)?;
            if credentials.is_none() {
                return Ok(to_pages(parse_pages(&doc, &base)?));
            }
            (credentials, base)
        };
        if let Some((token, csrf)) = credentials
            && !self.verify(&token, &csrf).await?
        {
            return Ok(Vec::new());
        }
        let (doc, _) = self.fetch_doc(&chapter_url).await?;
        Ok(to_pages(parse_pages(&doc, &base)?))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing page image".to_owned())),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn catalog_urls_follow_the_original_parameter_order() {
        let source = Comicaso::new("id", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.catalog_url(1, "", None).unwrap(),
            "https://comicaso.co/api/catalog-more?view=browse&scope=general&offset=0"
        );
        assert_eq!(
            source.catalog_url(2, " love ", Some(&[])).unwrap(),
            "https://comicaso.co/api/catalog-more?view=browse&scope=general&q=love&sort=updated&offset=24"
        );
        assert_eq!(
            source
                .catalog_url(1, "", Some(&[select(0, 2), select(1, 2)]))
                .unwrap(),
            "https://comicaso.co/api/catalog-more?view=browse&scope=general&type=Manhwa&status=Completed&sort=updated&offset=0"
        );
    }

    #[test]
    fn the_scope_preference_changes_the_catalog_scope() {
        let source = Comicaso::new("id", Net::Tape("unused".into()), Arc::new(|| 0));
        source.settings.set(1, PrefValue::Text("all".to_owned()));
        assert_eq!(
            source.catalog_url(1, "", None).unwrap(),
            "https://comicaso.co/api/catalog-more?view=browse&scope=all&offset=0"
        );
    }
}
