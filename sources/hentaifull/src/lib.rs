mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::Tag;
use crate::parse::Document;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaifull.net";

pub struct Hentaifull {
    info: SourceInfo,
    net: Net,
    tags: Mutex<Option<Vec<Tag>>>,
}

impl Hentaifull {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_224_200_195_412_086_514,
                name: "HentaiFull".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiFull ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            tags: Mutex::new(None),
        }
    }

    fn cached_tags(&self) -> Option<Vec<Tag>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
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

    async fn load_tags(&self) -> Result<(), SourceError> {
        let mut tags = Vec::new();
        let mut page = 1;
        loop {
            let document = self
                .fetch_document(format!("{BASE_URL}/tags?page={page}"))
                .await?;
            tags.extend(parse::tags(&document)?);
            if !parse::has_next_page(&document)? {
                break;
            }
            page += 1;
        }
        if tags.is_empty() {
            return Err(SourceError::Other("No tags found".to_owned()));
        }
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(tags);
        }
        Ok(())
    }

    async fn manga_list(&self, list: Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut list = list;
        list.query_pairs_mut()
            .append_pair("page", &page.to_string());
        let document = self.fetch_document(list.to_string()).await?;
        parse::listing(&document)
    }
}

fn list_url(segments: &[&str]) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    for segment in segments {
        if segment.is_empty() {
            continue;
        }
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push(segment);
    }
    Ok(url)
}

#[async_trait]
impl Source for Hentaifull {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(tags) = self.cached_tags() {
            return Ok(filters::build(Some(&tags)));
        }
        let _preload = self.load_tags().await;
        Ok(filters::build(None))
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
        let document = self.fetch_document(format!("{BASE_URL}/")).await?;
        parse::popular(&document)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(list_url(&[])?, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filter_changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if !query.is_empty() {
            let segment = format!("{query}.html");
            return self.manga_list(list_url(&[&segment])?, page).await;
        }
        let tag = self
            .cached_tags()
            .and_then(|tags| filters::selected_tag(filter_changes, &tags));
        let list = if let Some(slug) = tag {
            list_url(&["tag", &slug])?
        } else {
            let category = filters::selected_category(filter_changes);
            list_url(&category.split('/').collect::<Vec<_>>())?
        };
        self.manga_list(list, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let document = self
            .fetch_document(format!("{BASE_URL}/hentai/{}", manga.url))
            .await?;
        let details = SManga {
            initialized: true,
            ..parse::manga_details(manga, &document)?
        };
        let chapters = parse::chapter_list(&document)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/hentai/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/hentai/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let document = self
            .fetch_document(format!("{BASE_URL}/hentai/{}", chapter.url))
            .await?;
        parse::page_list(&document)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_paths_build_like_the_site_urls() {
        assert_eq!(
            list_url(&["category", "manhwa"])
                .map(|url| url.to_string())
                .ok(),
            Some("https://hentaifull.net/category/manhwa".to_owned())
        );
        assert_eq!(
            list_url(&[]).map(|url| url.to_string()).ok(),
            Some("https://hentaifull.net/".to_owned())
        );
    }
}
