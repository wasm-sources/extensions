mod html;
mod markdown;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::base_url_of;
use crate::parse::{Item, SearchResponse, next_page, parse_details, parse_listing, search_item};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://characterdesignreferences.com";
const SEARCH_PATH: &str = "api/search/GeneralSearch";
const SEARCH_SIZE: i64 = 200;
const SOURCE_ID: i64 = 2_016_619_251_694_025_505;

#[derive(Debug, PartialEq, Eq)]
pub struct Section {
    pub title: &'static str,
    first_collection: &'static str,
    collection_prefix: Option<&'static str>,
    pub title_is_artist: bool,
}

impl Section {
    const ART_OF_ANIMATION: Self = Self {
        title: "Art of Animation",
        first_collection: "art-of-animation-1",
        collection_prefix: Some("art-of-animation-"),
        title_is_artist: false,
    };
    const ARTIST_OF_THE_WEEK: Self = Self {
        title: "Artist of the Week",
        first_collection: "artists-of-the-week",
        collection_prefix: Some("artist-of-the-week-"),
        title_is_artist: true,
    };
    const INTERVIEWS: Self = Self {
        title: "Artist Interviews",
        first_collection: "blog-interviews",
        collection_prefix: Some("blog-interviews-"),
        title_is_artist: true,
    };
    const WINNERS: Self = Self {
        title: "Challenge Winners",
        first_collection: "winners1",
        collection_prefix: Some("winners"),
        title_is_artist: false,
    };
    const SPOTLIGHT: Self = Self {
        title: "Challengers Spotlight",
        first_collection: "challengers-spotlights",
        collection_prefix: None,
        title_is_artist: false,
    };

    pub const ALL: [Self; 5] = [
        Self::ART_OF_ANIMATION,
        Self::ARTIST_OF_THE_WEEK,
        Self::INTERVIEWS,
        Self::WINNERS,
        Self::SPOTLIGHT,
    ];

    #[must_use]
    pub fn of(collection: &str) -> Option<&'static Self> {
        Self::ALL
            .iter()
            .find(|section| section.contains(collection))
    }

    fn contains(&self, collection: &str) -> bool {
        collection == self.first_collection
            || self.collection_prefix.is_some_and(|prefix| {
                collection
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.parse::<i32>().is_ok())
            })
    }

    fn collection(&self, number: i32) -> Option<String> {
        if number == 1 {
            Some(self.first_collection.to_owned())
        } else {
            self.collection_prefix
                .map(|prefix| format!("{prefix}{number}"))
        }
    }

    #[must_use]
    fn is_numbered(&self) -> bool {
        self.collection_prefix.is_some()
    }

    #[must_use]
    pub fn is_winners(&self) -> bool {
        self.first_collection == Self::WINNERS.first_collection
    }
}

pub struct CharacterDesignReferences {
    info: SourceInfo,
    net: Net,
    collection_cursor: Mutex<i32>,
    search_cursor: Mutex<i64>,
}

impl CharacterDesignReferences {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Character Design References ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Character Design References".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            collection_cursor: Mutex::new(1),
            search_cursor: Mutex::new(0),
        }
    }

    fn take_cursor(cursor: &Mutex<i32>) -> i32 {
        match cursor.lock() {
            Ok(mut guard) => {
                let value = *guard;
                *guard = value.saturating_add(1);
                value
            }
            Err(_) => 1,
        }
    }

    fn take_search_cursor(cursor: &Mutex<i64>) -> i64 {
        match cursor.lock() {
            Ok(mut guard) => {
                let value = *guard;
                *guard = value.saturating_add(1);
                value
            }
            Err(_) => 0,
        }
    }

    fn set_cursor(cursor: &Mutex<i32>, value: i32) {
        if let Ok(mut guard) = cursor.lock() {
            *guard = value;
        }
    }

    fn set_search_cursor(cursor: &Mutex<i64>, value: i64) {
        if let Ok(mut guard) = cursor.lock() {
            *guard = value;
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_item(&self, url: &str) -> Result<Item, SourceError> {
        let json_url = with_format_json(url)?;
        let response = self.net.send(Request::get(json_url)).await?.success()?;
        Item::parse(&response.text())
    }

    async fn section_listing(
        &self,
        section: &Section,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::set_cursor(&self.collection_cursor, 1);
        } else if let Ok(mut guard) = self.collection_cursor.lock() {
            *guard = (*guard).max(page);
        }
        loop {
            let number = Self::take_cursor(&self.collection_cursor);
            let Some(collection) = section.collection(number) else {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            };
            let mut url = Url::parse(BASE_URL)
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
            url.set_path(&format!("/{collection}"));
            let mut mangas = Vec::new();
            let mut next = Some(url.to_string());
            let mut first = true;
            while let Some(page_url) = next.take() {
                let fetched = self.get_doc(&page_url).await;
                let (doc, base) = if first {
                    first = false;
                    match fetched {
                        Ok(pair) => pair,
                        Err(SourceError::Http { code: 404 }) => {
                            return Ok(MangasPage {
                                mangas: Vec::new(),
                                has_next_page: false,
                            });
                        }
                        Err(SourceError::Http { code: 401 }) => break,
                        Err(error) => return Err(error),
                    }
                } else {
                    fetched?
                };
                mangas.extend(parse_listing(&doc, &base)?);
                next = next_page(&doc, &base);
            }
            if !mangas.is_empty() {
                return Ok(MangasPage {
                    mangas,
                    has_next_page: section.is_numbered(),
                });
            }
        }
    }

    async fn search_query(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let state = filters
                .iter()
                .find(|change| change.position == 1)
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .and_then(|state| Section::ALL.get(state))
                .unwrap_or(&Section::ART_OF_ANIMATION);
            return self.section_listing(state, page).await;
        }
        if page == 1 {
            Self::set_search_cursor(&self.search_cursor, 0);
        } else if let Ok(mut guard) = self.search_cursor.lock() {
            *guard = (*guard).max(i64::from(page) - 1);
        }
        loop {
            let cursor = Self::take_search_cursor(&self.search_cursor);
            let url = search_url(query.trim(), cursor)?;
            let response = self.net.send(Request::get(url)).await?.success()?;
            let parsed: SearchResponse = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(format!("invalid search json: {error}")))?;
            let mangas: Vec<SManga> = parsed.items.iter().filter_map(search_item).collect();
            let has_next_page = (cursor + 1) * SEARCH_SIZE < parsed.total_count;
            if !mangas.is_empty() || !has_next_page {
                return Ok(MangasPage {
                    mangas,
                    has_next_page,
                });
            }
        }
    }
}

pub(crate) fn resolve(url: &str) -> Option<Url> {
    Url::parse(BASE_URL).ok()?.join(url).ok()
}

fn percent_encode(value: &str) -> String {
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

fn search_url(query: &str, cursor: i64) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.set_path(&format!("/{SEARCH_PATH}"));
    url.set_query(Some(&format!(
        "q={}&p={cursor}&size={SEARCH_SIZE}",
        percent_encode(query)
    )));
    Ok(url.into())
}

fn with_format_json(url: &str) -> Result<String, SourceError> {
    let mut parsed = Url::parse(url)
        .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
    parsed.query_pairs_mut().append_pair("format", "json");
    Ok(parsed.into())
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

impl CharacterDesignReferences {
    fn section_of_url(url: &Url) -> Result<&'static Section, SourceError> {
        url.path_segments()
            .and_then(|mut segments| segments.next())
            .and_then(Section::of)
            .ok_or_else(|| SourceError::Other(format!("unknown section in {url}")))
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
impl Source for CharacterDesignReferences {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search covers every section".to_owned(),
            },
            Filter::Select {
                name: "Section".to_owned(),
                values: Section::ALL
                    .iter()
                    .map(|section| section.title.to_owned())
                    .collect(),
                default: 0,
            },
        ])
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
        self.section_listing(&Section::ART_OF_ANIMATION, page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_query(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = manga_url(&manga);
        let item = self.get_item(&url).await?;
        let parsed = Url::parse(&url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let section = Self::section_of_url(&parsed)?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let (details, chapter) = parse_details(&item, &manga, section, &base)?;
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
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let item = self.get_item(&format!("{BASE_URL}{}", chapter.url)).await?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let urls = parse::image_urls(&scraper::Html::parse_fragment(&item.body), &base)?;
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_parse_collection_names() {
        assert_eq!(
            Section::of("art-of-animation-3").map(|section| section.title),
            Some("Art of Animation")
        );
        assert_eq!(
            Section::of("winners1").map(|section| section.title),
            Some("Challenge Winners")
        );
        assert_eq!(
            Section::of("challengers-spotlights").map(|section| section.title),
            Some("Challengers Spotlight")
        );
        assert_eq!(Section::of("art-of-animation-x"), None);
        assert_eq!(Section::of("short-picks-26"), None);
    }

    #[test]
    fn collections_count_from_one() {
        assert_eq!(
            Section::ART_OF_ANIMATION.collection(1).as_deref(),
            Some("art-of-animation-1")
        );
        assert_eq!(
            Section::ART_OF_ANIMATION.collection(4).as_deref(),
            Some("art-of-animation-4")
        );
        assert_eq!(Section::SPOTLIGHT.collection(2), None);
    }

    #[test]
    fn search_urls_encode_the_query() {
        assert_eq!(
            search_url("love", 0).ok().as_deref(),
            Some(
                "https://characterdesignreferences.com/api/search/GeneralSearch?q=love&p=0&size=200"
            )
        );
        assert_eq!(
            search_url("a b", 1).ok().as_deref(),
            Some(
                "https://characterdesignreferences.com/api/search/GeneralSearch?q=a%20b&p=1&size=200"
            )
        );
    }

    #[test]
    fn item_urls_ask_for_json() {
        assert_eq!(
            with_format_json("https://characterdesignreferences.com/art-of-animation-1/a")
                .ok()
                .as_deref(),
            Some("https://characterdesignreferences.com/art-of-animation-1/a?format=json")
        );
    }

    #[test]
    fn post_paths_need_two_sections() {
        let post =
            Url::parse("https://characterdesignreferences.com/art-of-animation-1/art-of-berserk")
                .map(|url| parse::is_post_path(&url));
        assert_eq!(post, Ok(true));
        let listing = Url::parse("https://characterdesignreferences.com/art-of-animation-1")
            .map(|url| parse::is_post_path(&url));
        assert_eq!(listing, Ok(false));
    }
}
