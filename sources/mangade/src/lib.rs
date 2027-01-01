mod dates;
mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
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

use crate::dto::{Chapter, Manga, MangaListPage, Payload};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangade.io";
const API_URL: &str = "https://api.mangade.io/api";
const NAME: &str = "MangaDE";
const SOURCE_ID: i64 = 3_447_999_145_778_061_665;
const PAGE_SIZE: i32 = 20;

pub struct MangaDE {
    info: SourceInfo,
    net: Net,
}

impl MangaDE {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn browse(
        &self,
        page: i32,
        query: &str,
        state: &filters::FilterState,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{API_URL}/comics?page={page}&size={PAGE_SIZE}");
        if !query.is_empty() {
            url.push_str("&name=");
            url.push_str(&encode_query_value(query));
        }
        for (key, value) in state.query_pairs() {
            url.push('&');
            url.push_str(key);
            url.push('=');
            url.push_str(&encode_query_value(&value));
        }
        let payload: Payload<MangaListPage> = self.read(&url).await?;
        let (mangas, has_next_page) = payload.data.to_mangas_page()?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn query_parameter(manga_url: &str, name: &str) -> Result<Option<String>, SourceError> {
        let full = format!("{BASE_URL}{manga_url}");
        let url = Url::parse(&full).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(url
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned()))
    }

    fn required_parameter(manga_url: &str, name: &str) -> Result<String, SourceError> {
        Self::query_parameter(manga_url, name)?
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
    }

    fn path_segment(manga_url: &str, index: usize) -> String {
        let Ok(full) = Url::parse(&format!("{BASE_URL}{manga_url}")) else {
            return String::new();
        };
        let segments: Vec<&str> = full.path_segments().map_or_default(Iterator::collect);
        segments
            .get(index)
            .map_or_else(String::new, |segment| (*segment).to_owned())
    }

    fn manga_web_url(manga: &SManga) -> String {
        let slug = Self::path_segment(&manga.url, 0);
        let mid = Self::query_parameter(&manga.url, "mid")
            .ok()
            .flatten()
            .unwrap_or_else(|| "null".to_owned());
        format!("{BASE_URL}/comic/{slug}-pid{mid}")
    }

    fn chapter_web_url(chapter: &SChapter) -> String {
        let manga_slug = Self::path_segment(&chapter.url, 0);
        let chapter_slug = Self::path_segment(&chapter.url, 1);
        let mid = Self::query_parameter(&chapter.url, "mid")
            .ok()
            .flatten()
            .unwrap_or_else(|| "null".to_owned());
        format!("{BASE_URL}/comic/{manga_slug}-{mid}/{chapter_slug}")
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some("mangade.io") {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first() != Some(&"comic") {
            return Ok(None);
        }
        let Some(id) = segments.get(1).and_then(|segment| {
            segment
                .rsplit('-')
                .next()
                .map(|suffix| suffix.trim_start_matches("pid"))
                .filter(|id| !id.is_empty())
        }) else {
            return Ok(None);
        };
        let payload: Payload<Manga> = self.read(&format!("{API_URL}/comics/{id}/view")).await?;
        let mut manga = payload.data.to_smanga();
        manga.initialized = true;
        Ok(Some(manga))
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

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for MangaDE {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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
        self.browse(page, "", &filters::FilterState::sort_only(filters::POPULAR))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "", &filters::FilterState::sort_only(filters::LATEST))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.browse(page, query, &filters::FilterState::from_changes(changes))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = Self::required_parameter(&manga.url, "mid")?;
        let payload: Payload<Manga> = self.read(&format!("{API_URL}/comics/{id}/view")).await?;
        let mut details = payload.data.to_smanga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: payload.data.to_schapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_web_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_web_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = Self::required_parameter(&chapter.url, "cid")?;
        let payload: Payload<Chapter> = self.read(&format!("{API_URL}/chapters/{id}/view")).await?;
        Ok(payload.data.to_page_list())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

    #[test]
    fn query_values_are_percent_encoded_like_okhttp() {
        assert_eq!(encode_query_value("love"), "love");
        assert_eq!(encode_query_value("a b"), "a%20b");
        assert_eq!(encode_query_value("a,b:c"), "a%2Cb%3Ac");
        assert_eq!(encode_query_value("é"), "%C3%A9");
    }

    #[test]
    fn manga_web_urls_use_the_pid_slug() {
        let manga = SManga {
            url: "/one-piece?mid=45719".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            MangaDE::manga_web_url(&manga),
            "https://mangade.io/comic/one-piece-pid45719"
        );
    }

    #[test]
    fn chapter_web_urls_keep_the_manga_slug_and_mid() {
        let chapter = SChapter {
            url: "/one-piece/chapter-1157?cid=779347&mid=45719".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            MangaDE::chapter_web_url(&chapter),
            "https://mangade.io/comic/one-piece-45719/chapter-1157"
        );
    }

    #[test]
    fn a_missing_mid_is_an_error() {
        assert!(MangaDE::required_parameter("/one-piece", "mid").is_err());
        assert_eq!(
            MangaDE::required_parameter("/one-piece?mid=1", "mid").unwrap_or_default(),
            "1"
        );
    }
}
