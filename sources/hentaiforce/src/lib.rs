mod date;
mod html;
mod markdown;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_posted;
use crate::html::doc_base_url;
use crate::parse::{
    parse_gallery_list, parse_manga_details, parse_reader_pages, posted, reader_payload,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaiforce.net";
const SOURCE_ID: i64 = 3_523_945_650_915_299_214;
const ENGLISH_POPULAR: [&str; 3] = ["language", "english", "popular"];
const NEXT_PAGE_HINT: &str =
    "Text search ignores Category and Language; Category wins over Language";
const RELEVANT_HINT: &str = "Relevant applies to text search only";

const SORT_OPTIONS: [(&str, Option<&str>); 3] = [
    ("Latest", None),
    ("Popular", Some("popular")),
    ("Relevant", Some("relevant")),
];

const CATEGORY_OPTIONS: [(&str, Option<&str>); 6] = [
    ("Any", None),
    ("Manga", Some("manga")),
    ("Doujin", Some("doujin")),
    ("Comic", Some("comic")),
    ("CG Hentai", Some("cg-hentai")),
    ("Image Western Set", Some("image-western-set")),
];

const LANGUAGE_OPTIONS: [(&str, Option<&str>); 7] = [
    ("Any", None),
    ("English", Some("english")),
    ("Japanese", Some("japanese")),
    ("Chinese", Some("chinese")),
    ("Korean", Some("korean")),
    ("Spanish", Some("spanish")),
    ("Speechless", Some("speechless")),
];

pub struct HentaiForce {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl HentaiForce {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiForce".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiForce ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }

    async fn gallery_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(url).await?;
        parse_gallery_list(&doc, &base)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/view/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/view/{}/1", chapter.url)
    }
}

#[must_use]
pub fn list_url(segments: &[&str], page: i32) -> String {
    let mut url = format!("{BASE_URL}/{}", segments.join("/"));
    if page > 1 {
        if segments.is_empty() {
            url.push_str("page/");
        } else {
            url.push('/');
        }
        url.push_str(&page.to_string());
    }
    url
}

#[must_use]
pub fn search_url(query: &str, sort: Option<&str>, page: i32) -> String {
    let mut url = String::from(BASE_URL);
    url.push_str("/search?q=");
    url.push_str(&encode_query_component(query.trim()));
    if let Some(sort) = sort {
        url.push_str("&sort=");
        url.push_str(sort);
    }
    if page > 1 {
        let _formatted = write!(url, "&page={page}");
    }
    url
}

fn encode_query_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let keeps_escape = bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit);
            out.push_str(if keeps_escape { "%" } else { "%25" });
            index += 1;
            continue;
        }
        let reserved = matches!(byte, b' ' | b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=');
        if reserved || !(0x20..=0x7e).contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
        index += 1;
    }
    out
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn select_filter(name: &str, options: &[(&str, Option<&str>)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn option_value<'a>(options: &[(&str, Option<&'a str>)], state: usize) -> Option<&'a str> {
    options.get(state).and_then(|(_, value)| *value)
}

#[async_trait]
impl Source for HentaiForce {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: NEXT_PAGE_HINT.to_owned(),
            },
            Filter::Header {
                name: RELEVANT_HINT.to_owned(),
            },
            select_filter("Sort", &SORT_OPTIONS),
            select_filter("Category", &CATEGORY_OPTIONS),
            select_filter("Language", &LANGUAGE_OPTIONS),
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.gallery_list(list_url(&ENGLISH_POPULAR, page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.gallery_list(list_url(&[], page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = option_value(&SORT_OPTIONS, select_state(filters, 2));
        if !query.trim().is_empty() {
            let url = search_url(query, sort, page);
            return self.gallery_list(url).await;
        }
        let category = option_value(&CATEGORY_OPTIONS, select_state(filters, 3));
        let language = option_value(&LANGUAGE_OPTIONS, select_state(filters, 4));
        let popular = sort == Some("popular");
        let segments: Vec<&str> = if let Some(category) = category {
            with_popular(&["category", category], popular)
        } else if let Some(language) = language {
            with_popular(&["language", language], popular)
        } else if popular {
            ENGLISH_POPULAR.to_vec()
        } else {
            Vec::new()
        };
        self.gallery_list(list_url(&segments, page)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_doc(Self::manga_url(&manga)).await?;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_posted(posted(&doc)?.as_deref(), (self.now)()),
            memo: Map::new(),
            ..Default::default()
        };
        let mut details = parse_manga_details(&doc, &base)?;
        details.url = manga.url;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _, _) = self.get_doc(Self::chapter_url(chapter)).await?;
        parse_reader_pages(&reader_payload(&doc)?)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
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

fn with_popular<'a>(segments: &[&'a str], popular: bool) -> Vec<&'a str> {
    let mut out = segments.to_vec();
    if popular {
        out.push("popular");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_match_the_site_layout() {
        assert_eq!(
            list_url(&ENGLISH_POPULAR, 1),
            "https://hentaiforce.net/language/english/popular"
        );
        assert_eq!(
            list_url(&ENGLISH_POPULAR, 2),
            "https://hentaiforce.net/language/english/popular/2"
        );
        assert_eq!(list_url(&[], 1), "https://hentaiforce.net/");
        assert_eq!(list_url(&[], 3), "https://hentaiforce.net/page/3");
        assert_eq!(
            list_url(&["category", "comic", "popular"], 1),
            "https://hentaiforce.net/category/comic/popular"
        );
    }

    #[test]
    fn search_urls_carry_the_query_sort_and_page() {
        assert_eq!(
            search_url("love", None, 1),
            "https://hentaiforce.net/search?q=love"
        );
        assert_eq!(
            search_url(" love ", None, 2),
            "https://hentaiforce.net/search?q=love&page=2"
        );
        assert_eq!(
            search_url("a b", Some("relevant"), 1),
            "https://hentaiforce.net/search?q=a%20b&sort=relevant"
        );
        assert_eq!(
            search_url("a&b=c", None, 1),
            "https://hentaiforce.net/search?q=a%26b%3Dc"
        );
        assert_eq!(
            search_url("50% off", None, 1),
            "https://hentaiforce.net/search?q=50%25%20off"
        );
        assert_eq!(
            search_url("caf%C3%A9", None, 1),
            "https://hentaiforce.net/search?q=caf%C3%A9"
        );
    }
}
