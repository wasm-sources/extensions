mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{
    find_series_card, parse_chapters, parse_page_images, parse_series, parse_series_list,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://pelateam.org";
const SOURCE_ID: i64 = 5_135_856_828_016_450_786;

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

const QUERY_RESERVED: &[u8] = b" \"#<>";
const PATH_RESERVED: &[u8] = b" \"#<>`?{}";

#[must_use]
pub fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn canonicalize(component: &str, reserved: &[u8]) -> String {
    let bytes = component.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes
                    .get(index + 1)
                    .and_then(|&b| char::from(b).to_digit(16)),
                bytes
                    .get(index + 2)
                    .and_then(|&b| char::from(b).to_digit(16)),
            )
            && let Ok(decoded) = u8::try_from(high * 16 + low)
            && decoded >= 0x21
            && !reserved.contains(&decoded)
        {
            out.push(decoded);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| component.to_owned())
}

#[must_use]
pub fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = canonicalize(parsed.path(), PATH_RESERVED);
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&canonicalize(query, QUERY_RESERVED));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

pub struct PelaTeam {
    info: SourceInfo,
    net: Net,
}

impl PelaTeam {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "PelaTeam".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("PelaTeam ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn reader_url() -> String {
        format!("{BASE_URL}/Computer/")
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{}?manga={}", Self::reader_url(), encode_query(&manga.url))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_series(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_doc(Self::reader_url()).await?;
        parse_series_list(&doc, &base)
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

#[async_trait]
impl Source for PelaTeam {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.fetch_series().await?,
            has_next_page: false,
        })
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
        let needle = query.trim().to_lowercase();
        let mangas = self
            .fetch_series()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let card = find_series_card(&doc)?;
        let mut details = parse_series(card, &base)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let (doc, _) = self.get_doc(chapter_url.clone()).await?;
        let base = Url::parse(&chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid url {chapter_url}: {error}")))?;
        Ok(parse_page_images(&doc, &base))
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

    fn source() -> PelaTeam {
        PelaTeam::new("it", Net::Tape("unused".into()), Arc::new(|| 0))
    }

    fn manga(name: &str) -> SManga {
        SManga {
            url: name.to_owned(),
            title: Some(name.to_owned()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: None,
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    #[test]
    fn manga_urls_encode_the_name_like_okhttp() {
        let source = source();
        assert_eq!(
            PelaTeam::manga_url(&manga("One-Punch Man - Murata")),
            "https://pelateam.org/Computer/?manga=One-Punch%20Man%20-%20Murata"
        );
        assert_eq!(
            PelaTeam::manga_url(&manga("/a+b")),
            "https://pelateam.org/Computer/?manga=%2Fa%2Bb"
        );
        assert_eq!(source.info().id, SOURCE_ID);
    }

    #[test]
    fn strip_domain_canonicalizes_escapes() {
        assert_eq!(
            strip_domain("https://pelateam.org/Computer/?volume=%7ECAP%7E&chapter=a+%28261%29"),
            "/Computer/?volume=~CAP~&chapter=a+(261)"
        );
        assert_eq!(strip_domain("/relative"), "/relative");
    }
}
