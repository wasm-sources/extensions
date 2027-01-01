#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod labels;
mod settings;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterItem, Data, List, Manga, Reader};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 1_900_395_790_630_760_038;
const CDN_URL: &str = "https://cdn.zonatmo.to";
const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct ZonatmoTo {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl ZonatmoTo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Zonatmo.to (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Zonatmo.to (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(settings::MIRRORS[0].to_owned()),
                home_url: Some(settings::MIRRORS[0].to_owned()),
            },
            net,
            settings: Settings::new(),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn api_url(&self) -> String {
        format!("{}/wp-api/api", self.base_url())
    }

    fn uploads_url(&self) -> String {
        format!("{}/wp-content/uploads", self.base_url())
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn query(params: &[(&str, String)]) -> String {
        params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&")
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let body = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?
            .text();
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn listing(&self, url: &str) -> Result<MangasPage, SourceError> {
        let Data { data }: Data<List<Manga>> = self.get(url).await?;
        let uploads = self.uploads_url();
        Ok(MangasPage {
            mangas: data
                .items
                .into_iter()
                .map(|m| m.into_smanga(&uploads))
                .collect(),
            has_next_page: data.pagination.has_next,
        })
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let params = filters::params(page, query, changes);
        let url = format!("{}/listing/manga?{}", self.api_url(), Self::query(&params));
        self.listing(&url).await
    }

    async fn details(&self, manga_url: &str) -> Result<SManga, SourceError> {
        let Data { data }: Data<Manga> = self.get(manga_url).await?;
        Ok(data.into_smanga(&self.uploads_url()))
    }

    async fn chapter_page(&self, url: &str, page: i32) -> Result<List<ChapterItem>, SourceError> {
        let response: Data<List<ChapterItem>> = self
            .get(&format!("{url}/chapters?page={page}&order=desc"))
            .await?;
        Ok(response.data)
    }

    async fn chapters(&self, url: &str, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let first = self.chapter_page(url, 1).await?;
        let mut items = first.items;
        for page in 2..=first.pagination.total_pages {
            items.extend(self.chapter_page(url, page).await?.items);
        }
        Ok(items
            .into_iter()
            .map(|item| item.into_schapter(slug))
            .collect())
    }

    fn cdn_image_url(jit: &str, image: &str) -> String {
        format!("{CDN_URL}/manga/{jit}/{image}")
    }
}

#[async_trait]
impl Source for ZonatmoTo {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(&format!(
            "{}/tops/views/month?page={page}&postsPerPage=50",
            self.api_url()
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && url.host_str().is_some_and(|h| {
                matches!(h.trim_start_matches("www."), "zonatmo.to" | "otakuteca.net")
            })
            && let Some(mut path) = url.path_segments()
            && path.next() == Some("manga")
            && let Some(slug) = path.next().filter(|s| !s.is_empty())
        {
            let mut manga = self
                .details(&format!("{}/single/manga/{slug}", self.api_url()))
                .await?;
            manga.initialized = true;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        self.search_page(page, query, changes).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let manga_url = format!("{}/single/manga/{slug}", self.api_url());
        let details = if fetch_details {
            self.details(&manga_url).await?
        } else {
            manga
        };
        let updated = if fetch_chapters {
            self.chapters(&manga_url, &slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
            chapters: updated,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}/manga/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: Data<Reader> = self
            .get(&format!("{}/single/manga/{}", self.api_url(), chapter.url))
            .await?;
        let details = response.data.chapter;
        Ok(details
            .images_sorted()
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(Self::cdn_image_url(details.jit(), image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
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
    fn cdn_urls_keep_the_jit_path() {
        assert_eq!(
            ZonatmoTo::cdn_image_url("a/b", "1.webp"),
            "https://cdn.zonatmo.to/manga/a/b/1.webp"
        );
    }

    #[test]
    fn query_values_are_okhttp_encoded() {
        assert_eq!(ZonatmoTo::encode("genres[]"), "genres%5B%5D");
        assert_eq!(
            ZonatmoTo::query(&[("page", "2".to_owned()), ("order", "asc".to_owned())]),
            "page=2&order=asc"
        );
    }
}
