mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{document_base, parse_chapters, parse_details, parse_pages};
use crate::sites::{Quirk, Site};

pub struct SoloManga {
    site: Site,
    info: SourceInfo,
    net: Net,
    updates: Mutex<HashSet<String>>,
}

impl SoloManga {
    #[must_use]
    pub fn new(site: Site, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: site.supports_latest,
            is_configurable: false,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            info,
            net,
            updates: Mutex::default(),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.site.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base URL: {error}")))
    }

    fn single_manga(&self) -> SManga {
        SManga {
            url: "/".to_owned(),
            title: Some(self.site.manga_title.clone()),
            ..SManga::default()
        }
    }

    fn listing(&self, matches: bool) -> MangasPage {
        MangasPage {
            mangas: matches.then(|| self.single_manga()).into_iter().collect(),
            has_next_page: false,
        }
    }

    fn absolute(&self, path: &str) -> String {
        format!("{}{path}", self.site.base_url)
    }

    fn request_with_referer(&self, url: impl Into<String>) -> Request {
        Request::get(url).header("Referer", self.absolute("/"))
    }

    async fn get_document(&self, url: Url) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(self.request_with_referer(url.to_string()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn start_update<'a>(&'a self, url: &'a str) -> Result<UpdateGuard<'a>, SourceError> {
        let mut updates = self
            .updates
            .lock()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if !updates.insert(url.to_owned()) {
            return Err(SourceError::Other(
                "getMangaUpdate must not be called concurrently for same manga".to_owned(),
            ));
        }
        drop(updates);
        Ok(UpdateGuard {
            updates: &self.updates,
            url,
        })
    }

    fn image_request(&self, url: String) -> Request {
        if self.site.quirks.contains(&Quirk::OmitImageReferer) {
            Request::get(url)
        } else {
            self.request_with_referer(url)
        }
    }

    async fn fetch(&self, request: Request) -> Result<Fetched, SourceError> {
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

struct UpdateGuard<'a> {
    updates: &'a Mutex<HashSet<String>>,
    url: &'a str,
}

impl Drop for UpdateGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut updates) = self.updates.lock() {
            updates.remove(self.url);
        }
    }
}

#[async_trait]
impl Source for SoloManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(self.listing(true))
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
        let matches = match Url::parse(query) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                url.host_str() == self.base()?.host_str()
            }
            _ => fold_case(&self.site.manga_title).contains(&fold_case(query)),
        };
        Ok(self.listing(matches))
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)"
                    .to_owned(),
            ));
        }
        let _update = self.start_update(&manga.url)?;
        let (doc, base) = self.get_document(self.base()?).await?;
        let manga = parse_details(&doc, &self.site, self.single_manga())?;
        let chapters = parse_chapters(&doc, &base, &self.site)?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga = manga.map(|manga| self.absolute(&manga.url));
        let chapters = chapters
            .iter()
            .map(|chapter| Some(self.absolute(&chapter.url)))
            .collect();
        Ok((manga, chapters))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Url::parse(&self.absolute(&chapter.url))
            .map_err(|error| SourceError::Other(format!("invalid chapter URL: {error}")))?;
        let (doc, base) = self.get_document(url).await?;
        parse_pages(
            &doc,
            &base,
            &self.site,
            self.base()?.host_str().unwrap_or_default(),
        )
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self.fetch(self.image_request(url)).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(self.request_with_referer(url)).await
    }
}

fn fold_case(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut upper = character.to_uppercase();
            let first = upper.next().unwrap_or(character);
            let simple_upper = if upper.next().is_none() {
                first
            } else {
                character
            };
            simple_upper.to_lowercase().next().unwrap_or(simple_upper)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(stem: &str) -> SoloManga {
        SoloManga::new(
            sites::site(stem).unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
    }

    #[tokio::test]
    async fn search_resolves_any_http_url_on_the_exact_site_host() {
        let source = source("kaijimangaonline");
        for query in ["", "KAİJİ", "http://w9.kaijimanga.com:8080/any/path"] {
            let listing = source.search(2, query, &[]).await.unwrap();
            assert_eq!(listing.mangas.len(), 1, "{query}");
        }
        for query in [
            "kaiji manga",
            "https://kaijimanga.com/",
            "https://example.test/kaiji",
        ] {
            let listing = source.search(1, query, &[]).await.unwrap();
            assert_eq!(listing.mangas, Vec::<SManga>::new(), "{query}");
        }
    }

    #[test]
    fn one_punch_man_omits_the_referer_on_page_images_only() {
        let image = "https://images.mangafreak.me/page.jpg";
        let one_punch = source("onepunchmanonline");
        let ruri_dragon = source("ruridragonmangaonline");
        assert_eq!(
            one_punch.image_request(image.to_owned()).headers,
            Vec::<(String, String)>::new()
        );
        assert_eq!(
            one_punch.request_with_referer(image).headers,
            [(
                "Referer".to_owned(),
                "https://w21.1punchman.com/".to_owned()
            )]
        );
        assert_eq!(
            ruri_dragon.image_request(image.to_owned()).headers,
            [(
                "Referer".to_owned(),
                "https://w2.ruridragon.com/".to_owned()
            )]
        );
    }
}
