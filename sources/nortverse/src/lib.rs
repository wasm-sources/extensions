use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nortverse.com";
const SOURCE_ID: i64 = 2_836_009_758_311_292_809;
const NPE: &str = "java.lang.NullPointerException: null";
const EMPTY_LIST: &str = "java.util.NoSuchElementException: List is empty.";
const THUMBNAIL: &str = "https://i0.wp.com/nortverse.com/wp-content/uploads/2023/02/cropped-Site-Icon.png?fit=512%2C512&ssl=1";

pub struct Nortverse {
    info: SourceInfo,
    net: Net,
}

impl Nortverse {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nortverse".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Nortverse ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn comic() -> SManga {
        SManga {
            url: "/comic/".to_owned(),
            title: Some("Nortverse".to_owned()),
            author: Some("nortuet".to_owned()),
            artist: Some("nortuet".to_owned()),
            description: Some("Tara and Beverly".to_owned()),
            status: 1,
            thumbnail_url: Some(THUMBNAIL.to_owned()),
            ..SManga::default()
        }
    }

    async fn comic_strips(&self, page: i32) -> Result<(Option<i32>, Vec<ComicDto>), SourceError> {
        let url = format!(
            "{BASE_URL}/wp-json/wp/v2/comic?order=asc&per_page=100&page={page}&_fields=slug%2Ctitle%2Cdate_gmt"
        );
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let total_pages = header(&response, "x-wp-totalpages").and_then(|value| value.parse().ok());
        let strips: Vec<ComicDto> = serialize(&response.text())?;
        Ok((total_pages, strips))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[derive(Deserialize)]
struct ComicDto {
    slug: String,
    title: RenderedDto,
    date_gmt: String,
}

impl ComicDto {
    fn to_schapter(&self, number: usize) -> SChapter {
        SChapter {
            url: self.slug.clone(),
            name: format!("#{number}. {}", unescape_entities(&self.title.rendered)),
            date_upload: parse_date(&format!("{}Z", self.date_gmt)),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ContentDto {
    content: RenderedDto,
}

#[derive(Deserialize)]
struct RenderedDto {
    rendered: String,
}

fn header<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn serialize<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_date(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
}

fn without_resize(url: &str) -> String {
    let (head, query) = match url.split_once('?') {
        Some((head, query)) => (head, Some(query)),
        None => (url, None),
    };
    let Some(query) = query else {
        return url.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let name = pair.split_once('=').map_or(*pair, |(name, _)| name);
            percent_decode(name) != "resize"
        })
        .collect();
    if kept.is_empty() {
        head.to_owned()
    } else {
        format!("{head}?{}", kept.join("&"))
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let Some(hex) = bytes.get(index + 1..index + 3)
            && let Ok(text) = std::str::from_utf8(hex)
            && let Ok(byte) = u8::from_str_radix(text, 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[async_trait]
impl Source for Nortverse {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![Self::comic()],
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
        let needle = query.to_lowercase();
        let manga = Self::comic();
        let matches = [&manga.title, &manga.author, &manga.description]
            .into_iter()
            .flatten()
            .any(|field| field.to_lowercase().contains(&needle));
        Ok(MangasPage {
            mangas: if matches { vec![manga] } else { Vec::new() },
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        _manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut comic = Self::comic();
        comic.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: comic,
                chapters,
                related: None,
            });
        }
        let (total_pages, first) = self.comic_strips(1).await?;
        let total_pages = total_pages.ok_or_else(|| SourceError::Other(NPE.to_owned()))?;
        let mut strips = first;
        let mut page = 2;
        while page <= total_pages {
            strips.extend(self.comic_strips(page).await?.1);
            page += 1;
        }
        let mut list: Vec<SChapter> = strips
            .iter()
            .enumerate()
            .map(|(index, strip)| strip.to_schapter(index + 1))
            .collect();
        list.reverse();
        Ok(MangaUpdate {
            manga: comic,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/comic/{}/", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!(
            "{BASE_URL}/wp-json/wp/v2/comic?slug={}&_fields=content",
            chapter.url
        );
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let entries: Vec<ContentDto> = serialize(&response.text())?;
        let content = entries
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other(EMPTY_LIST.to_owned()))?
            .content
            .rendered;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let document = Html::parse_fragment(&content);
        let selector = selector("img")?;
        Ok(document
            .select(&selector)
            .enumerate()
            .map(|(index, image)| {
                let source = image.attr("src").unwrap_or_default();
                let absolute = base
                    .join(source)
                    .map_or_else(|_| source.to_owned(), Into::into);
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(without_resize(&absolute)),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

fn selector(css: &str) -> Result<scraper::Selector, SourceError> {
    scraper::Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_dates_parse_with_the_utc_suffix() {
        assert_eq!(parse_date("2024-03-26T11:13:11Z"), 1_711_451_591_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn entities_in_titles_are_decoded() {
        assert_eq!(
            unescape_entities("Christmas at Sarah&#8217;s #3"),
            "Christmas at Sarah’s #3"
        );
        assert_eq!(unescape_entities("Plain title"), "Plain title");
    }

    #[test]
    fn resize_parameters_are_dropped() {
        assert_eq!(
            without_resize("https://i0.wp.com/a.png?resize=940%2C767&ssl=1"),
            "https://i0.wp.com/a.png?ssl=1"
        );
        assert_eq!(
            without_resize("https://i0.wp.com/a.png?ssl=1&resize=1%2C2"),
            "https://i0.wp.com/a.png?ssl=1"
        );
        assert_eq!(
            without_resize("https://i0.wp.com/a.png"),
            "https://i0.wp.com/a.png"
        );
    }

    #[test]
    fn chapter_titles_are_numbered() {
        let strip = ComicDto {
            slug: "christmas-at-sarahs-3".to_owned(),
            title: RenderedDto {
                rendered: "Christmas at Sarah&#8217;s #3".to_owned(),
            },
            date_gmt: "2026-12-06T13:19:17".to_owned(),
        };
        let chapter = strip.to_schapter(500);
        assert_eq!(chapter.url, "christmas-at-sarahs-3");
        assert_eq!(chapter.name, "#500. Christmas at Sarah’s #3");
        assert_eq!(chapter.chapter_number.to_bits(), (-1.0_f32).to_bits());
        assert_ne!(chapter.date_upload, 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
