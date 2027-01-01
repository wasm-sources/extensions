mod dto;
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
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::dto::SearchDto;
use crate::parse::Document;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cmanhua.com";
const POPULAR_SORT: &str = "views_desc";
const LATEST_SORT: &str = "updated_desc";

struct Listing {
    key: String,
    page: i32,
    body: String,
    url: String,
}

pub struct Cmanhua {
    info: SourceInfo,
    net: Net,
    listing: Mutex<Option<Listing>>,
}

impl Cmanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_460_126_106_933_105_633,
                name: "CManhua".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("CManhua ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            listing: Mutex::new(None),
        }
    }

    async fn fetch_raw(&self, url: String) -> Result<(String, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok((response.text(), response.url))
    }

    async fn post_back(
        &self,
        action: String,
        body: String,
    ) -> Result<(String, String), SourceError> {
        let response = self
            .net
            .send(
                Request::post(action, body.into_bytes())
                    .header("Content-Type", "application/x-www-form-urlencoded"),
            )
            .await?
            .success()?;
        Ok((response.text(), response.url))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn cached_listing(&self, key: &str, page: i32) -> Option<(i32, String, String)> {
        let guard = self.listing.lock().ok()?;
        let cached = guard
            .as_ref()
            .filter(|listing| listing.key == key && listing.page <= page)?;
        let result = Some((cached.page, cached.body.clone(), cached.url.clone()));
        drop(guard);
        result
    }

    async fn fetch_listing(&self, key: String, page: i32) -> Result<MangasPage, SourceError> {
        let (mut current, mut body, mut url) = if let Some(cached) = self.cached_listing(&key, page)
        {
            cached
        } else {
            let (body, url) = self.fetch_raw(key.clone()).await?;
            (1, body, url)
        };
        while current < page {
            let form = {
                let document = Document::parse(body.clone(), url.clone())?;
                let Some(target) = parse::next_page_target(&document)? else {
                    return Ok(MangasPage {
                        mangas: Vec::new(),
                        has_next_page: false,
                    });
                };
                parse::postback_body(&document, &target)?
            };
            (body, url) = self.post_back(form.0, form.1).await?;
            current += 1;
        }
        let document = Document::parse(body, url)?;
        let mangas = parse::listing(&document)?;
        let has_next_page = parse::next_page_target(&document)?.is_some();
        if let Ok(mut guard) = self.listing.lock() {
            *guard = Some(Listing {
                key,
                page: current,
                body: document.body.clone(),
                url: document.url,
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

fn browse_url(sort: &str, status: &str) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("orderBy", sort);
    if !status.is_empty() {
        serializer.append_pair("status", status);
    }
    format!("{BASE_URL}/Browse?{}", serializer.finish())
}

fn search_handler_url(query: &str) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("q", query);
    format!(
        "{BASE_URL}/Modules/Search/SearchHandler.ashx?{}",
        serializer.finish()
    )
}

#[async_trait]
impl Source for Cmanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(browse_url(POPULAR_SORT, ""), page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(browse_url(LATEST_SORT, ""), page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if !query.is_empty() {
            let items: Vec<SearchDto> = self.get_json(search_handler_url(query)).await?;
            return Ok(MangasPage {
                mangas: items.iter().map(SearchDto::to_manga).collect(),
                has_next_page: false,
            });
        }
        let sort = filters::selected_part(filters, filters::SORT_POSITION, filters::SORT_OPTIONS);
        let status =
            filters::selected_part(filters, filters::STATUS_POSITION, filters::STATUS_OPTIONS);
        self.fetch_listing(browse_url(sort, status), page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (body, url) = self
            .fetch_raw(format!("{BASE_URL}/comic/{}", manga.url))
            .await?;
        let (details, forms) = {
            let document = Document::parse(body.clone(), url.clone())?;
            let details = parse::details(&document)?;
            if !fetch_chapters {
                return Ok(MangaUpdate {
                    manga: details,
                    chapters,
                    related: None,
                });
            }
            let forms = parse::range_targets(&document)?
                .iter()
                .map(|target| parse::postback_body(&document, target))
                .collect::<Result<Vec<_>, _>>()?;
            (details, forms)
        };
        let mut pages = vec![(body, url)];
        for (action, form) in forms {
            pages.push(self.post_back(action, form).await?);
        }
        let mut found: Vec<SChapter> = Vec::new();
        for (body, url) in pages {
            let document = Document::parse(body, url)?;
            found.extend(parse::chapters(&document)?);
        }
        let mut seen: Vec<String> = Vec::new();
        let mut unique: Vec<SChapter> = Vec::new();
        for chapter in found {
            if !seen.contains(&chapter.url) {
                seen.push(chapter.url.clone());
                unique.push(chapter);
            }
        }
        unique.reverse();
        Ok(MangaUpdate {
            manga: details,
            chapters: unique,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/comic/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/ReadComic?id={}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (body, url) = self
            .fetch_raw(format!("{BASE_URL}/ReadComic?id={}", chapter.url))
            .await?;
        parse::pages(&Document::parse(body, url)?)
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

impl Cmanhua {
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_urls_skip_an_empty_status() {
        assert_eq!(
            browse_url(POPULAR_SORT, ""),
            "https://cmanhua.com/Browse?orderBy=views_desc"
        );
        assert_eq!(
            browse_url(LATEST_SORT, "ongoing"),
            "https://cmanhua.com/Browse?orderBy=updated_desc&status=ongoing"
        );
    }

    #[test]
    fn search_handler_encodes_the_query() {
        assert_eq!(
            search_handler_url("love"),
            "https://cmanhua.com/Modules/Search/SearchHandler.ashx?q=love"
        );
    }
}
