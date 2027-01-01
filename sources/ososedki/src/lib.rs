#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod html;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::AlbumsResponse;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ososedki.com";
const BASE_HOST: &str = "ososedki.com";
const IMAGE_WIDTH: &str = "1280";
const IMAGE_FALLBACK_WIDTH: &str = "604";

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct Ososedki {
    info: SourceInfo,
    net: Net,
}

impl Ososedki {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 703_138_310_497_011_533,
                name: "OSOSEDKI".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("OSOSEDKI ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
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

    fn albums_url(page: i32, filter: Option<(&str, &str)>) -> String {
        let mut params: Vec<(&str, String)> = vec![("page", page.to_string())];
        if let Some((kind, value)) = filter {
            params.push(("type", kind.to_owned()));
            params.push(("value", value.to_owned()));
        }
        format!("{BASE_URL}/api/albums?{}", Self::query(&params))
    }

    fn photo_url(album_id: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build album url".to_owned()))?
            .push("photos")
            .push(album_id);
        Ok(url)
    }

    fn is_supported_host(host: &str) -> bool {
        host.eq_ignore_ascii_case(BASE_HOST)
            || host.eq_ignore_ascii_case(&format!("www.{BASE_HOST}"))
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn albums(
        &self,
        page: i32,
        filter: Option<(&str, &str)>,
    ) -> Result<MangasPage, SourceError> {
        let response = self.get(&Self::albums_url(page, filter)).await?;
        let data: AlbumsResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        parse::albums(&data.html, &base, data.has_more)
    }

    async fn details(&self, album_id: &str) -> Result<MangaUpdate, SourceError> {
        let url = Self::photo_url(album_id)?;
        let response = self.get(url.as_str()).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let document = Html::parse_document(&response.text());
        let (manga, chapter) = parse::details(&document, album_id, &base)?;
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    fn fallback_image_url(raw_url: &str) -> Option<String> {
        let mut url = Url::parse(raw_url).ok()?;
        let segments = html::segments(&url);
        if segments.len() < 3 || *segments.first()? != "images" || *segments.get(1)? != "a" {
            return None;
        }
        if *segments.get(2)? != IMAGE_WIDTH {
            return None;
        }
        let mut path: Vec<String> = segments;
        *path.get_mut(2)? = String::from(IMAGE_FALLBACK_WIDTH);
        url.set_path(&format!("/{}", path.join("/")));
        Some(url.into())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        if response.code == 404
            && let Some(retry) = Self::fallback_image_url(&response.url)
        {
            return Ok(self
                .net
                .send(Request::get(retry))
                .await?
                .success()?
                .into_fetched());
        }
        Ok(response.success()?.into_fetched())
    }

    async fn albums_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        if !url.host_str().is_some_and(Self::is_supported_host) {
            return Ok(MangasPage::default());
        }
        if let Some(album_id) = parse::album_id_from_url(url) {
            let update = self.details(&album_id).await?;
            return Ok(MangasPage {
                mangas: vec![update.manga],
                has_next_page: false,
            });
        }
        let Some((kind, value)) = parse::type_and_value(url) else {
            return Ok(MangasPage::default());
        };
        self.albums(page, Some((&kind, &value))).await
    }
}

#[async_trait]
impl Source for Ososedki {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.albums(page, Some(("top", "1"))).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.albums(page, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = Url::parse(query.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
        {
            return self.albums_by_url(&url, page).await;
        }
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.popular(page).await;
        }
        self.albums(page, Some(("search", trimmed))).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.details(&manga.url).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.and_then(|manga| Self::photo_url(&manga.url).ok().map(Into::into));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::photo_url(&chapter.url).ok().map(Into::into))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::photo_url(&chapter.url)?;
        let response = self.get(url.as_str()).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let document = Html::parse_document(&response.text());
        parse::pages(&document, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn builds_the_album_listing_request() {
        assert_eq!(
            Ososedki::albums_url(1, Some(("top", "1"))),
            "https://ososedki.com/api/albums?page=1&type=top&value=1"
        );
        assert_eq!(
            Ososedki::albums_url(2, None),
            "https://ososedki.com/api/albums?page=2"
        );
    }

    #[test]
    fn builds_the_photo_url_for_any_album_id() {
        assert_eq!(
            Ososedki::photo_url("-196439351_282852958")
                .expect("url")
                .as_str(),
            "https://ososedki.com/photos/-196439351_282852958"
        );
        assert_eq!(
            Ososedki::photo_url("/zzzz-missing").expect("url").as_str(),
            "https://ososedki.com/photos/%2Fzzzz-missing"
        );
    }

    #[test]
    fn falls_back_to_a_smaller_width_for_404_images() {
        assert_eq!(
            Ososedki::fallback_image_url("https://ososedki.com/images/a/1280/1/2/3.webp")
                .as_deref(),
            Some("https://ososedki.com/images/a/604/1/2/3.webp")
        );
        assert_eq!(
            Ososedki::fallback_image_url("https://ososedki.com/images/a/604/1/2/3.webp"),
            None
        );
        assert_eq!(
            Ososedki::fallback_image_url("https://ososedki.com/photos/1_2"),
            None
        );
    }

    #[test]
    fn ignores_a_foreign_host_for_url_queries() {
        assert!(Ososedki::is_supported_host("OSOSEDKI.com"));
        assert!(Ososedki::is_supported_host("www.ososedki.com"));
        assert!(!Ososedki::is_supported_host("example.com"));
    }
}
