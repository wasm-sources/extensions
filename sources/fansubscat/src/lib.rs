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
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterDto, MangaDto, PageDto, ResultDto};
use crate::filters::{build_filter_list, search_query_pairs};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PAGE_SIZE: usize = 20;

pub struct FansubsCat {
    config: Site,
    info: SourceInfo,
    net: Net,
}

impl FansubsCat {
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

    fn api_base_url(&self) -> String {
        self.config.api_base_url.clone().unwrap_or_else(|| {
            self.config
                .base_url
                .replace("https://manga.", "https://api.")
        })
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!(
            "{}/{}",
            self.config.base_url,
            chapter.url.replace('/', "?f=")
        )
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: ResultDto<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.result)
    }

    async fn fetch_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let items: Vec<MangaDto> = self.get_json(url).await?;
        let mangas: Vec<SManga> = items.into_iter().map(MangaDto::into_smanga).collect();
        let has_next_page = mangas.len() >= PAGE_SIZE;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_manga_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let url = format!("{}/manga/details/{slug}", self.api_base_url());
        let dto: MangaDto = self.get_json(url).await?;
        Ok(dto.into_smanga())
    }

    async fn fetch_chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let url = format!("{}/manga/chapters/{slug}", self.api_base_url());
        let items: Vec<ChapterDto> = self.get_json(url).await?;
        Ok(items.into_iter().map(ChapterDto::into_schapter).collect())
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let Some(slug) = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .filter(|segment| !segment.trim().is_empty())
        else {
            return Ok(None);
        };
        Ok(Some(self.fetch_manga_details(slug).await?))
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/manga/search/{page}", self.api_base_url()))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        let pairs = search_query_pairs(self.config.is_hentai_site, query, filters);
        {
            let mut query_pairs = url.query_pairs_mut();
            for (key, value) in pairs {
                query_pairs.append_pair(&key, &value);
            }
        }
        Ok(url)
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

fn slug_from_path(value: &str) -> &str {
    value.rsplit_once('/').map_or(value, |(_, tail)| tail)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for FansubsCat {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/manga/popular/{page}", self.api_base_url());
        self.fetch_manga_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/manga/recent/{page}", self.api_base_url());
        self.fetch_manga_list(url).await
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
        self.fetch_manga_list(url.to_string()).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filter_list(self.config.is_hentai_site))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_from_path(&manga.url).to_owned();
        let mut updated_manga = if fetch_details {
            self.fetch_manga_details(&slug).await?
        } else {
            manga
        };
        updated_manga.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.fetch_chapter_list(&slug).await?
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
        let id = slug_from_path(&chapter.url);
        let url = format!("{}/manga/pages/{id}", self.api_base_url());
        let pages: Vec<PageDto> = self.get_json(url).await?;
        pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| {
                let index =
                    i32::try_from(index).map_err(|error| SourceError::Other(error.to_string()))?;
                Ok(page.into_page(index))
            })
            .collect()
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
    fn slug_and_urls_match_the_theme() -> Result<(), SourceError> {
        assert_eq!(slug_from_path("final-girl"), "final-girl");
        assert_eq!(slug_from_path("/zzzz-missing"), "zzzz-missing");
        assert_eq!(slug_from_path("final-girl/13637"), "13637");

        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = FansubsCat::new(
            sites::site("fansubscat").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(source.api_base_url(), "https://api.fansubs.cat");
        assert_eq!(
            source.search_url(1, "love", &[])?.as_str(),
            "https://api.fansubs.cat/manga/search/1?type=all&query=love"
        );
        let chapter = SChapter {
            url: "final-girl/13637".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_url(&chapter),
            "https://manga.fansubs.cat/final-girl?f=13637"
        );
        Ok(())
    }
}
