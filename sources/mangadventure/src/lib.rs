mod dto;
mod filters;

pub mod sites;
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
use url::Url;

use crate::dto::{parse_chapters, parse_mangas_page, parse_pages, parse_series};
use crate::filters::{build_filters, parse_filter_changes};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct MangAdventure {
    config: Site,
    info: SourceInfo,
    net: Net,
}

impl MangAdventure {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self { config, info, net }
    }

    fn api_url(&self) -> String {
        format!("{}/api/v2", self.config.base_url)
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let filter_query = parse_filter_changes(&self.config, filters);
        let mut url = Url::parse(&format!("{}/series", self.api_url()))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("title", query)
            .append_pair("author", &filter_query.author)
            .append_pair("artist", &filter_query.artist)
            .append_pair("status", &filter_query.status)
            .append_pair("sort", &filter_query.sort)
            .append_pair("categories", &filter_query.categories);
        Ok(url)
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn fetch_manga(&self, slug: &str) -> Result<SManga, SourceError> {
        let body = self
            .get_text(format!("{}/series/{slug}", self.api_url()))
            .await?;
        parse_series(&body)
    }

    async fn fetch_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let body = self
            .get_text(format!(
                "{}/series/{slug}/chapters?date_format=timestamp",
                self.api_url()
            ))
            .await?;
        parse_chapters(&body)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(slug) = segments.get(1).copied() else {
            return Ok(None);
        };
        Ok(Some(self.fetch_manga(slug).await?))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/reader/{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}/chapters/{}/read", self.api_url(), chapter.url)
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for MangAdventure {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .get_text(format!("{}/series?page={page}&sort=-views", self.api_url()))
            .await?;
        parse_mangas_page(&body)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .get_text(format!(
                "{}/series?page={page}&sort=-latest_upload",
                self.api_url()
            ))
            .await?;
        parse_mangas_page(&body)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = self.search_url(page, query, filters)?;
        let body = self.get_text(url.to_string()).await?;
        parse_mangas_page(&body)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.config))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let mut updated_manga = if fetch_details {
            self.fetch_manga(&slug).await?
        } else {
            manga
        };
        updated_manga.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&slug).await?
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self
            .get_text(format!(
                "{}/chapters/{}/pages?track=true",
                self.api_url(),
                chapter.url
            ))
            .await?;
        parse_pages(&body)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_url_includes_all_uri_filters() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = MangAdventure::new(
            sites::site("arcrelight").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            source.search_url(1, "love", &[])?.as_str(),
            "https://arc-relight.com/api/v2/series?page=1&title=love&author=&artist=&status=Any&sort=&categories="
        );
        Ok(())
    }
}
