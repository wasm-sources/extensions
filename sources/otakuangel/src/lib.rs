use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Explore, Home, Popular, Reader, Series};
use crate::svelte::route_data;

mod dto;
mod filters;
mod svelte;

#[cfg(target_arch = "wasm32")]
mod wasm;

const BASE: &str = "https://otakuangel.com";
const CDN: &str = "https://angel.cdnotakuangel.com";
const QUERY_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'*')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_');

pub struct OtakuAngel {
    net: Net,
    info: SourceInfo,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl OtakuAngel {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: 2_964_530_292_665_029_215,
                name: "OtakuAngel".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("OtakuAngel ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            now,
        }
    }

    async fn data<T: DeserializeOwned>(
        &self,
        mut url: Url,
        referer: &str,
    ) -> Result<Option<T>, SourceError> {
        url.set_fragment(None);
        let response = self
            .net
            .send(
                Request::get(url.to_string())
                    .header("Referer", referer)
                    .header("Accept", "*/*")
                    .header("Cache-Control", "max-age=600"),
            )
            .await?
            .success()?;
        route_data(&response.text())?
            .map(|data| {
                serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
            })
            .transpose()
    }

    async fn series(&self, id: &str) -> Result<Option<Series>, SourceError> {
        let referer = format!("{BASE}/manga/{id}");
        self.data(parse_url(&format!("{referer}/__data.json"))?, &referer)
            .await
    }

    async fn listing(&self, route: &str, url: Url) -> Result<MangasPage, SourceError> {
        let referer = format!("{BASE}/{route}");
        if route == "populer" {
            let data: Popular = self.data(url, &referer).await?.ok_or_else(null_data)?;
            Ok(data.into_page())
        } else {
            let data: Explore = self.data(url, &referer).await?.ok_or_else(null_data)?;
            Ok(data.into_page())
        }
    }

    async fn search_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut mangas = Vec::new();
        if matches!(
            url.host_str(),
            Some("otakuangel.com" | "www.otakuangel.com")
        ) {
            let segments: Vec<_> = url
                .path_segments()
                .into_iter()
                .flatten()
                .map(|part| percent_decode_str(part).decode_utf8_lossy())
                .collect();
            if let [route] = segments.as_slice()
                && matches!(route.as_ref(), "populer" | "kesfet")
            {
                let mut data_url = list_url(route, page)?;
                copy_list_query(url, &mut data_url);
                return self.listing(route, data_url).await;
            }
            let mut parts = segments
                .iter()
                .filter(|part| !part.is_empty())
                .map(AsRef::as_ref);
            if parts.next() == Some("manga")
                && let Some(slug) = parts.next()
                && let Some(id) = slug
                    .split('-')
                    .next()
                    .filter(|id| !id.is_empty() && id.chars().all(is_decimal_digit))
                && let Some(series) = self.series(id).await?
                && !series.manga.is_novel()
            {
                mangas.push(series.manga.into_details());
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(
                Request::get(url)
                    .header("Referer", format!("{BASE}/"))
                    .header(
                        "Accept",
                        "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
                    ),
            )
            .await?
            .success()?
            .into_fetched())
    }
}

fn is_decimal_digit(character: char) -> bool {
    static DIGIT: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\p{Nd}$").ok());
    DIGIT
        .as_ref()
        .is_some_and(|re| re.is_match(character.encode_utf8(&mut [0; 4])))
}

fn null_data() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))
}

fn manga_url(path: &str) -> String {
    format!("{BASE}/manga/{path}")
}

fn list_url(route: &str, page: i32) -> Result<Url, SourceError> {
    parse_url(&format!("{BASE}/{route}/__data.json?sayfa={page}"))
}

fn append_query(url: &mut Url, name: &str, value: Option<&str>) {
    let name = utf8_percent_encode(name, QUERY_COMPONENT);
    let mut query = format!("{}&{name}", url.query().unwrap_or_default());
    if let Some(value) = value {
        let value = utf8_percent_encode(value, QUERY_COMPONENT);
        let _formatted = write!(query, "={value}");
    }
    url.set_query(Some(&query));
}

fn decode_query_component(value: &str) -> String {
    percent_decode_str(&value.replace('+', " "))
        .decode_utf8_lossy()
        .into_owned()
}

fn query_parameters(url: &Url) -> impl Iterator<Item = (String, Option<String>)> + '_ {
    url.query()
        .into_iter()
        .flat_map(|query| query.split('&'))
        .map(|part| {
            let (name, value) = part
                .split_once('=')
                .map_or((part, None), |(name, value)| (name, Some(value)));
            (
                decode_query_component(name),
                value.map(decode_query_component),
            )
        })
}

fn copy_list_query(source: &Url, destination: &mut Url) {
    let pairs: Vec<_> = query_parameters(source).collect();
    let mut seen = std::collections::HashSet::new();
    for (name, _) in &pairs {
        if name != "sayfa" && seen.insert(name) {
            for (_, value) in pairs.iter().filter(|(key, _)| key == name) {
                append_query(destination, name, value.as_deref());
            }
        }
    }
}

fn reader_url(chapter_url: &Url) -> Result<Url, SourceError> {
    let mut data_url = chapter_url.clone();
    data_url
        .path_segments_mut()
        .map_err(|()| SourceError::Other("invalid chapter URL".to_owned()))?
        .pop_if_empty()
        .push("__data.json");
    Ok(data_url)
}

#[async_trait]
impl Source for OtakuAngel {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::definitions((self.now)()))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing("populer", list_url("populer", page)?).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = parse_url(&format!("{BASE}/__data.json?chaptersPage={page}"))?;
        let data: Home = self
            .data(url, &format!("{BASE}/"))
            .await?
            .ok_or_else(null_data)?;
        Ok(data.into_page())
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.search_by_url(&url, page).await;
        }
        let mut url = list_url("kesfet", page)?;
        let query = query.trim();
        if !query.is_empty() {
            append_query(&mut url, "ara", Some(query));
        }
        for (name, value) in filters::parameters(filters, (self.now)()) {
            append_query(&mut url, name, Some(&value));
        }
        self.listing("kesfet", url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()));
        }
        self.series(&manga.url)
            .await?
            .ok_or_else(null_data)?
            .into_update(&manga.url)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| manga_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(manga_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = parse_url(&manga_url(&chapter.url))?;
        let mut referer = chapter_url.clone();
        referer.set_fragment(None);
        let data: Reader = self
            .data(reader_url(&chapter_url)?, referer.as_str())
            .await?
            .ok_or_else(null_data)?;
        let version = query_parameters(&chapter_url)
            .find(|(name, _)| name == "version")
            .and_then(|(_, value)| value);
        data.into_pages(version.as_deref())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_file(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_reader_query_while_appending_the_data_path() {
        let url = parse_url("https://example.com/manga/7/2-x?version=a%2Bb").unwrap();
        assert_eq!(
            reader_url(&url).unwrap().as_str(),
            "https://example.com/manga/7/2-x/__data.json?version=a%2Bb"
        );
    }

    #[test]
    fn groups_deep_link_parameters_in_first_seen_order_and_replaces_the_page() {
        let source = parse_url("https://example.com/kesfet?x=a+b&sayfa=8&flag&x=c%2Bd").unwrap();
        let mut dest = list_url("kesfet", 2).unwrap();
        copy_list_query(&source, &mut dest);
        assert_eq!(dest.query(), Some("sayfa=2&x=a%20b&x=c%2Bd&flag"));
    }
}
