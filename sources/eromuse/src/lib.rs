mod browse;
mod doc;
mod html;
mod parse;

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
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::browse::Browse;
use crate::doc::Doc;
use crate::html::doc_base_url;
use crate::parse::parse_details;
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct EroMuse {
    config: Site,
    info: SourceInfo,
    net: Net,
}

impl EroMuse {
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

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn site_url(&self, path: &str) -> Result<String, SourceError> {
        Url::parse(&format!("{}{}", self.config.base_url, path))
            .map(Into::into)
            .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url, String), SourceError> {
        let response = self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?;
        let location = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &location)?;
        Ok((doc, base, location))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, page) = self.details_and_page(&manga).await?;
        let chapters = if fetch_chapters {
            self.chapters_from(page).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn details_and_page(&self, manga: &SManga) -> Result<(SManga, Doc), SourceError> {
        let (html, base, location) = self.get_doc(&self.manga_url(manga)).await?;
        let mut details = parse_details(html.root_element(), &base, &location, &self.config)?;
        details.title.clone_from(&manga.title);
        details.initialized = true;
        let page = self.extract(&html, &base, location)?;
        Ok((details, page))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != self.base()?.host_str() {
            return Ok(None);
        }
        let (doc, base, location) = self.get_doc(url.as_str()).await?;
        let mut manga = parse_details(doc.root_element(), &base, &location, &self.config)?;
        manga.title = Some(document_title(doc.root_element())?);
        Ok(Some(manga))
    }
}

fn document_title(root: scraper::ElementRef<'_>) -> Result<String, SourceError> {
    let title = html::select_jsoup(root, "title")?
        .into_iter()
        .next()
        .map_or_else(String::new, html::jsoup_text);
    Ok(title.split(" | ").next().unwrap_or_default().to_owned())
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for EroMuse {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(Browse::Popular, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(Browse::Latest, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        self.browse(Browse::Search { query, filters }, page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search only combines with sort!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Album".to_owned(),
                values: self
                    .config
                    .albums
                    .iter()
                    .map(|album| album.name.clone())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Sort Order".to_owned(),
                values: self
                    .config
                    .sorts
                    .iter()
                    .map(|sort| sort.name.clone())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(manga, chapters, fetch_chapters).await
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
        self.page_list_from(chapter).await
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
    use crate::sites::site;

    #[test]
    fn absolute_url_accepts_http_and_https_only() {
        assert!(absolute_url("https://comics.8muses.com/porn/album/a").is_some());
        assert!(absolute_url("ftp://comics.8muses.com/a").is_none());
        assert!(absolute_url("love").is_none());
    }

    #[tokio::test]
    async fn filters_list_the_site_albums_and_sorts() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let source = EroMuse::new(site("eightmuses").unwrap(), net, Arc::new(|| 0));
        let filters = source.filters().await?;
        assert_eq!(filters.len(), 4);
        assert!(matches!(
            filters.get(2).expect("expected test fixture entry"),
            Filter::Select { name, values, .. } if name == "Album" && values.len() == 73
        ));
        Ok(())
    }
}
