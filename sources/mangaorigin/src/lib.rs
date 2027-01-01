mod dto;
mod filters;
mod html;
mod markdown;
mod text;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Entry, FeedResponse};
use crate::html::{abs_url, parse_selector};
use crate::text::to_original_size;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://teammangaorigin.blogspot.com";
const READER_HOST: &str = "mangaoriginread.blogspot.com";
const READER_URL: &str = "https://mangaoriginread.blogspot.com";
const NAME: &str = "Manga Origin";
const SOURCE_ID: i64 = 4_359_631_801_518_093_704;
const READER_LABEL: &str = "readerLabel";
const PAGE_SIZE: i32 = 25;
const CHAPTER_PAGE_SIZE: i32 = 50;
const READER_LABEL_PAGES: usize = 5;

static POST_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/\d{4}/\d{2}/[^/]+\.html").ok());
static LABEL_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/search/label/[^/]+").ok());
static READER_LINK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"https?://mangaoriginread\.blogspot\.com(/\d{4}/\d{2}/[^"'?#]+\.html)"#).ok()
});

pub struct MangaOrigin {
    info: SourceInfo,
    net: Net,
}

impl MangaOrigin {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn feed_url(blog_url: &str, projection: &str, label: Option<&str>) -> String {
        let mut url = format!("{blog_url}/feeds/posts/{projection}");
        if let Some(label) = label {
            url.push_str("/-/");
            url.push_str(&encode_path_segment(label));
        }
        url.push_str("?alt=json");
        url
    }

    fn entry_url(blog_url: &str, path: &str, projection: &str) -> String {
        format!("{}&path={path}", Self::feed_url(blog_url, projection, None))
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_entry(
        &self,
        blog_url: &str,
        path: &str,
        projection: &str,
    ) -> Result<Entry, SourceError> {
        let feed: FeedResponse = self
            .read(&Self::entry_url(blog_url, path, projection))
            .await?;
        let mut entries = feed.entries().iter();
        let first = entries.next().ok_or_else(|| {
            SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
        })?;
        if entries.next().is_some() {
            return Err(SourceError::Other(
                "java.lang.IllegalArgumentException: List has more than one element.".to_owned(),
            ));
        }
        Ok(first.clone())
    }

    async fn find_entry(
        &self,
        blog_url: &str,
        path: &str,
        projection: &str,
    ) -> Result<Option<Entry>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::entry_url(blog_url, path, projection)))
            .await?;
        if response.code == 404 {
            return Ok(None);
        }
        if !response.is_success() {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let feed: FeedResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(match feed.entries() {
            [entry] => Some(entry.clone()),
            _ => None,
        })
    }

    async fn search_series(&self, terms: &str) -> Result<Vec<Entry>, SourceError> {
        let url = format!(
            "{}&q={}&max-results=5",
            Self::feed_url(BASE_URL, "summary", None),
            encode_query_value(&format!("\"{}\" {terms}", crate::dto::SERIES_SENTENCE))
        );
        let feed: FeedResponse = self.read(&url).await?;
        Ok(feed
            .entries()
            .iter()
            .filter(|entry| entry.is_series())
            .cloned()
            .collect())
    }

    async fn get_series(&self, label: &str) -> Result<Option<Entry>, SourceError> {
        let exact = self.search_series(&format!("label:\"{label}\"")).await?;
        if let Some(entry) = exact.into_iter().next() {
            return Ok(Some(entry));
        }
        let loose = self.search_series(label).await?;
        Ok(if loose.len() == 1 {
            loose.into_iter().next()
        } else {
            None
        })
    }

    async fn get_reader_label(&self, series_label: &str) -> Result<Option<String>, SourceError> {
        let url = format!(
            "{}&max-results=25",
            Self::feed_url(BASE_URL, "default", Some(series_label))
        );
        let feed: FeedResponse = self.read(&url).await?;
        let mut paths: Vec<String> = Vec::new();
        for entry in feed.entries() {
            let html = entry.html().unwrap_or_default();
            if let Some(regex) = READER_LINK.as_ref() {
                for found in regex.captures_iter(html) {
                    if let Some(path) = found.get(1)
                        && !paths.iter().any(|known| known == path.as_str())
                    {
                        paths.push(path.as_str().to_owned());
                    }
                }
            }
        }
        for path in paths.iter().take(READER_LABEL_PAGES) {
            if let Some(entry) = self.find_entry(READER_URL, path, "summary").await?
                && let Some(label) = entry.series_label()
            {
                return Ok(Some(label.to_owned()));
            }
        }
        Ok(None)
    }

    async fn get_chapter_page(
        &self,
        reader_label: &str,
        start: i32,
    ) -> Result<FeedResponse, SourceError> {
        let url = format!(
            "{}&start-index={start}&max-results={CHAPTER_PAGE_SIZE}",
            Self::feed_url(READER_URL, "summary", Some(reader_label))
        );
        self.read(&url).await
    }

    async fn get_chapter_list(&self, reader_label: &str) -> Result<Vec<SChapter>, SourceError> {
        let first = self.get_chapter_page(reader_label, 1).await?;
        let total = first.total()?;
        let mut pages = vec![first];
        let mut start = CHAPTER_PAGE_SIZE + 1;
        while start <= total {
            pages.push(self.get_chapter_page(reader_label, start).await?);
            start += CHAPTER_PAGE_SIZE;
        }
        let mut chapters = Vec::new();
        for page in &pages {
            for entry in page.entries() {
                chapters.push(entry.to_schapter()?);
            }
        }
        Ok(chapters)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let is_reader = url.host_str() == Some(READER_HOST);
        if !is_reader && url.host_str() != Some("teammangaorigin.blogspot.com") {
            return Ok(None);
        }
        let path = url.path();
        let label = if LABEL_PATH
            .as_ref()
            .is_some_and(|regex| regex.is_match(path))
        {
            let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
            segments.get(2).map(|segment| (*segment).to_owned())
        } else if POST_PATH.as_ref().is_some_and(|regex| regex.is_match(path)) {
            let entry = match self.find_entry(BASE_URL, path, "default").await? {
                Some(entry) => Some(entry),
                None if is_reader => self.find_entry(READER_URL, path, "summary").await?,
                None => None,
            };
            let Some(entry) = entry else {
                return Ok(None);
            };
            if entry.is_series() {
                let mut manga = entry.to_detailed_smanga()?;
                manga.initialized = true;
                return Ok(Some(manga));
            }
            entry.series_label().map(ToOwned::to_owned)
        } else {
            return Ok(None);
        };
        let Some(label) = label else {
            return Ok(None);
        };
        let Some(series) = self.get_series(&label).await? else {
            return Ok(None);
        };
        let entry = self.get_entry(BASE_URL, &series.path()?, "default").await?;
        let mut manga = entry.to_detailed_smanga()?;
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

fn encode_path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn selected_reader_label(manga: &SManga) -> Option<String> {
    manga
        .memo
        .get(READER_LABEL)
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
}

#[async_trait]
impl Source for MangaOrigin {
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
        self.search_page(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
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
        self.search_page(page, query, changes).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let reader_label = selected_reader_label(&manga);
        if !fetch_details && let Some(label) = reader_label {
            let chapters = if fetch_chapters {
                self.get_chapter_list(&label).await?
            } else {
                chapters
            };
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let entry = self.get_entry(BASE_URL, &manga.url, "default").await?;
        let label = match reader_label {
            Some(label) => Some(label),
            None => match entry.series_label() {
                Some(series_label) => self.get_reader_label(series_label).await?,
                None => None,
            },
        };
        let mut details = entry.to_detailed_smanga()?;
        details.initialized = true;
        let mut memo = serde_json::Map::new();
        if let Some(label) = &label {
            memo.insert(
                READER_LABEL.to_owned(),
                serde_json::Value::from(label.clone()),
            );
        }
        details.memo = memo;
        let chapters = if !fetch_chapters {
            chapters
        } else if let Some(label) = &label {
            self.get_chapter_list(label).await?
        } else {
            Vec::new()
        };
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{READER_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let entry = self.get_entry(READER_URL, &chapter.url, "default").await?;
        let html = entry
            .html()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let fragment = Html::parse_fragment(html);
        let images = parse_selector("img")?;
        Ok(fragment
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_original_size(&abs_url(image, "src", Some(READER_URL)))),
                music_key: None,
            })
            .collect())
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

impl MangaOrigin {
    async fn search_page(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut search = format!("\"{}\"", crate::dto::SERIES_SENTENCE);
        if let Some(genre) = filters::selected_genre(changes) {
            let _formatted = write!(search, " label:\"{genre}\"");
        }
        if !query.trim().is_empty() {
            let _formatted = write!(search, " {}", query.trim());
        }
        let url = format!(
            "{}&q={}&start-index={}&max-results={}",
            Self::feed_url(BASE_URL, "summary", None),
            encode_query_value(&search),
            (page - 1) * PAGE_SIZE + 1,
            PAGE_SIZE + 1
        );
        let feed: FeedResponse = self.read(&url).await?;
        let entries = feed.entries();
        let mangas = entries
            .iter()
            .take(usize::try_from(PAGE_SIZE).unwrap_or(usize::MAX))
            .filter(|entry| entry.is_series())
            .map(Entry::to_smanga)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: entries.len() > usize::try_from(PAGE_SIZE).unwrap_or(usize::MAX),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_urls_keep_the_recorded_parameter_order() {
        assert_eq!(
            MangaOrigin::feed_url(BASE_URL, "summary", None),
            "https://teammangaorigin.blogspot.com/feeds/posts/summary?alt=json"
        );
        assert_eq!(
            MangaOrigin::feed_url(READER_URL, "summary", Some("Mizutamari")),
            "https://mangaoriginread.blogspot.com/feeds/posts/summary/-/Mizutamari?alt=json"
        );
        assert_eq!(
            MangaOrigin::entry_url(
                BASE_URL,
                "/2022/01/mizutamari-ni-ukabu-shima.html",
                "default"
            ),
            "https://teammangaorigin.blogspot.com/feeds/posts/default?alt=json&path=/2022/01/mizutamari-ni-ukabu-shima.html"
        );
    }

    #[test]
    fn search_terms_are_percent_encoded_like_okhttp() {
        assert_eq!(
            encode_query_value("\"جميع الفصول\" label:\"أكشن\""),
            "%22%D8%AC%D9%85%D9%8A%D8%B9%20%D8%A7%D9%84%D9%81%D8%B5%D9%88%D9%84%22%20label%3A%22%D8%A3%D9%83%D8%B4%D9%86%22"
        );
    }

    #[test]
    fn reader_labels_keep_path_segment_safe_characters() {
        assert_eq!(encode_path_segment("Kaguya-Sama"), "Kaguya-Sama");
        assert_eq!(encode_path_segment("a b"), "a%20b");
    }
}
