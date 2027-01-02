mod filters;
mod svelte;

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

use crate::filters::{
    CATEGORY_OPTIONS, COUNTRY_OPTIONS, SORT_OPTIONS, STATUS_OPTIONS, build_filters, select_state,
};
use crate::sites::Site;
use crate::svelte::{SvelteData, parse_svelte_root};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct UzayManga {
    config: Site,
    info: SourceInfo,
    net: Net,
}

impl UzayManga {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let id = config.id;
        let info = SourceInfo {
            id,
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

    fn latest_url(&self, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/__data.json", self.config.base_url))
            .map_err(|error| SourceError::Other(format!("invalid latest url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("x-sveltekit-invalidated", "001");
        Ok(url)
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        sort_idx: usize,
        category_idx: usize,
        status_idx: usize,
        country_idx: usize,
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/manga/__data.json", self.config.base_url))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("search", query);
            }
            if let Some((_, sort)) = SORT_OPTIONS.get(sort_idx) {
                pairs.append_pair("sort", sort);
            }
            if category_idx != 0
                && let Some((_, category)) = CATEGORY_OPTIONS.get(category_idx)
            {
                pairs.append_pair("category", category);
            }
            if status_idx != 0
                && let Some((_, status)) = STATUS_OPTIONS.get(status_idx)
            {
                pairs.append_pair("status", status);
            }
            if country_idx != 0
                && let Some((_, country)) = COUNTRY_OPTIONS.get(country_idx)
            {
                pairs.append_pair("country", country);
            }
            pairs.append_pair("x-sveltekit-invalidated", "001");
        }
        Ok(url)
    }

    fn data_url(&self, path: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}{path}/__data.json", self.config.base_url))
            .map_err(|error| SourceError::Other(format!("invalid data url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("x-sveltekit-invalidated", "001");
        Ok(url)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_svelte(&self, url: &Url) -> Result<Option<SvelteData>, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        parse_svelte_root(&response.text())
    }

    async fn search_listing(
        &self,
        page: i32,
        query: &str,
        sort_idx: usize,
        category_idx: usize,
        status_idx: usize,
        country_idx: usize,
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(page, query, sort_idx, category_idx, status_idx, country_idx)?;
        let Some(svelte) = self.get_svelte(&url).await? else {
            return Ok(MangasPage::default());
        };
        let Some(root) = svelte.get_object(0) else {
            return Ok(MangasPage::default());
        };
        let Some(series_array) = svelte.resolve_array(root, "series") else {
            return Ok(MangasPage::default());
        };
        let mangas = svelte.to_manga_list(series_array, &self.config.base_url);
        let current_page = svelte.resolve_int(root, "currentPage").unwrap_or(1);
        let total_pages = svelte.resolve_int(root, "totalPages").unwrap_or(1);
        Ok(MangasPage {
            mangas,
            has_next_page: current_page < total_pages,
        })
    }

    async fn fetch_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
    ) -> Result<MangaUpdate, SourceError> {
        let url = self.data_url(&manga.url)?;
        let Some(svelte) = self.get_svelte(&url).await? else {
            manga.initialized = true;
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        };
        let Some(root) = svelte.get_object(0) else {
            manga.initialized = true;
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        };
        let Some(series_obj) = svelte.resolve_object(root, "series") else {
            manga.initialized = true;
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        };

        let mut updated_manga = svelte
            .parse_manga_details(series_obj, &self.config.base_url)
            .map_or_else(
                || manga.clone(),
                |mut parsed| {
                    parsed.url.clone_from(&manga.url);
                    parsed
                },
            );
        updated_manga.initialized = true;
        let updated_chapters = svelte.parse_chapter_list(series_obj);

        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|iter| iter.filter(|s| !s.is_empty()).collect());
        if segments.len() < 2 || *segments.first().ok_or(SourceError::NotFound)? != "manga" {
            return Ok(None);
        }
        let manga = SManga {
            url: format!("/manga/{}", *segments.get(1).ok_or(SourceError::NotFound)?),
            ..SManga::default()
        };
        let updated = self.fetch_update(manga, Vec::new()).await?.manga;
        Ok(updated
            .title
            .as_deref()
            .is_some_and(|title| !title.is_empty())
            .then_some(updated))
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

#[derive(serde::Deserialize)]
struct EnvSettings {
    #[serde(rename = "PUBLIC_CDN_URL")]
    cdn_url: String,
}

fn parse_env_cdn_url(body: &str) -> Option<String> {
    let json = body.split_once("env=")?.1.trim().trim_end_matches(';');
    serde_json::from_str::<EnvSettings>(json)
        .ok()
        .map(|settings| settings.cdn_url)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for UzayManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_listing(page, "", 1, 0, 0, 0).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.latest_url(page)?;
        let Some(svelte) = self.get_svelte(&url).await? else {
            return Ok(MangasPage::default());
        };
        let Some(root) = svelte.get_object(0) else {
            return Ok(MangasPage::default());
        };
        let Some(last_episodes) = svelte.resolve_object(root, "lastEpisodes") else {
            return Ok(MangasPage::default());
        };
        let Some(series_array) = svelte.resolve_array(last_episodes, "data") else {
            return Ok(MangasPage::default());
        };
        let current_page = svelte
            .resolve_int(last_episodes, "currentPage")
            .unwrap_or(1);
        let total_pages = svelte.resolve_int(last_episodes, "totalPage").unwrap_or(1);
        let mangas = svelte.to_manga_list(series_array, &self.config.base_url);
        Ok(MangasPage {
            mangas,
            has_next_page: current_page < total_pages,
        })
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
        let sort_idx = select_state(filters, 0);
        let category_idx = select_state(filters, 1);
        let status_idx = select_state(filters, 2);
        let country_idx = select_state(filters, 3);
        self.search_listing(page, query, sort_idx, category_idx, status_idx, country_idx)
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(manga, chapters).await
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
        let url = self.data_url(&chapter.url)?;
        let Some(svelte) = self.get_svelte(&url).await? else {
            return Ok(Vec::new());
        };
        let Some(root) = svelte.get_object(0) else {
            return Ok(Vec::new());
        };
        let Some(episode_obj) = svelte.resolve_object(root, "episode") else {
            return Ok(Vec::new());
        };
        let Some(images_array) = svelte.resolve_array(episode_obj, "images") else {
            return Ok(Vec::new());
        };
        let env_url = format!("{}/_app/env.js", self.config.base_url);
        let env_body = self
            .net
            .send(Request::get(&env_url))
            .await?
            .success()?
            .text();
        let cdn_url = parse_env_cdn_url(&env_body).or_else(|| self.config.cdn_url.clone());
        Ok(svelte.parse_page_list(images_array, &self.config.base_url, cdn_url.as_deref()))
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
    fn absolute_url_accepts_http_and_https_only() {
        assert!(absolute_url("https://uzaymanga.com/manga/test").is_some());
        assert!(absolute_url("http://uzaymanga.com/manga/test").is_some());
        assert!(absolute_url("ftp://uzaymanga.com/manga/test").is_none());
        assert!(absolute_url("love").is_none());
        assert!(absolute_url("").is_none());
    }

    #[test]
    fn urls_match_the_theme() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = UzayManga::new(
            sites::site("uzaymanga").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            source.latest_url(2)?.as_str(),
            "https://uzaymanga.com/__data.json?page=2&x-sveltekit-invalidated=001"
        );
        assert_eq!(
            source.search_url(1, "love", 0, 1, 2, 3)?.as_str(),
            "https://uzaymanga.com/manga/__data.json?page=1&search=love&sort=new&category=aksiyon&status=2&country=3&x-sveltekit-invalidated=001"
        );
        assert_eq!(
            source.data_url("/manga/demo")?.as_str(),
            "https://uzaymanga.com/manga/demo/__data.json?x-sveltekit-invalidated=001"
        );
        Ok(())
    }
}
