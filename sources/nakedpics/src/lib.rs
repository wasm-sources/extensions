#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::build_description;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hotnakedwomen.com";
const SOURCE_ID: i64 = 6_711_216_111_994_206_341;
const PAGE_SIZE: usize = 30;
const PAGE_SELECTOR: &str = "[itemprop=\"associatedMedia\"] > a[data-pswp-width]";
const CARD_SELECTOR: &str = "[itemprop=\"associatedMedia\"] > a[href]";
const TAG_SELECTOR: &str = "[itemtype$=\"ImageGallery\"] li > a";

static CID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\bCID\s*=\s*["']([^"']*)"#).ok());
static WHITESPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

#[derive(Deserialize)]
struct GalleryDto {
    #[serde(rename = "g_url")]
    url: String,
    desc: String,
    #[serde(rename = "t_url_460")]
    thumbnail_url: String,
    gid: String,
}

impl GalleryDto {
    fn to_smanga(&self, base_url: &Url) -> Option<SManga> {
        let ok = base_url.join(&self.url).ok().filter(|url| {
            url.host_str() == base_url.host_str()
                && url.path_segments().and_then(|mut segments| segments.next()) == Some("gals")
        })?;
        Some(SManga {
            url: ok.path().to_owned(),
            title: Some(remove_suffix(&self.desc, &format!(" {}", self.gid))),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: Some(self.thumbnail_url.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        })
    }
}

#[derive(Clone)]
struct Listing {
    url: Url,
    page_url: Url,
    cid: Option<String>,
}

pub struct NakedPics {
    info: SourceInfo,
    net: Net,
    listing: Mutex<Option<Listing>>,
}

impl NakedPics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "NakedPics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("NakedPics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            listing: Mutex::new(None),
        }
    }

    fn site_url(segments: &[&str]) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            for segment in segments {
                path.push(segment);
            }
            path.push("");
        }
        Ok(url)
    }

    fn cached_listing(&self, url: &Url) -> Option<Listing> {
        if let Ok(listing) = self.listing.lock()
            && let Some(listing) = listing.as_ref()
            && listing.url == *url
        {
            return Some(listing.clone());
        }
        None
    }

    async fn get_listing(
        &self,
        url: Url,
        page: i32,
        newest: bool,
    ) -> Result<MangasPage, SourceError> {
        let resolved = if let Some(listing) = self.cached_listing(&url).filter(|_| page > 1) {
            listing
        } else {
            let document = match self.net.send(Request::get(url.as_str())).await?.success() {
                Ok(response) => response,
                Err(SourceError::Http { code: 404 }) if is_search(&url) => {
                    return Ok(empty_page());
                }
                Err(error) => return Err(error),
            };
            let doc = Html::parse_document(&document.text());
            let page_url =
                Url::parse(&document.url).map_err(|error| SourceError::Other(error.to_string()))?;
            let fresh = Listing {
                url: url.clone(),
                page_url,
                cid: find_cid(&doc),
            };
            if let Ok(mut listing) = self.listing.lock() {
                *listing = Some(fresh.clone());
            }
            if page == 1 && !newest {
                return parse_cards(&doc, &fresh.page_url);
            }
            fresh
        };
        let mut page_url = resolved.page_url.clone();
        if newest {
            page_url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid listing url".to_owned()))?
                .push("newest")
                .push("");
        }
        let cid = resolved
            .cid
            .ok_or_else(|| SourceError::Other("No CID on the listing".to_owned()))?;
        {
            let mut query = page_url.query_pairs_mut();
            query.append_pair("cat", &cid.replace('+', " "));
            query.append_pair("limit", &PAGE_SIZE.to_string());
            query.append_pair("offset", &((page - 1) * 30).to_string());
            query.append_pair("lang", "en");
        }
        let response = self
            .net
            .send(Request::get(page_url.as_str()))
            .await?
            .success()?;
        let galleries: Vec<GalleryDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut seen = HashSet::new();
        let mangas = galleries
            .iter()
            .filter_map(|gallery| gallery.to_smanga(&base))
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: galleries.len() >= PAGE_SIZE,
        })
    }
}

fn empty_page() -> MangasPage {
    MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    }
}

fn is_search(url: &Url) -> bool {
    url.path_segments().and_then(|mut segments| segments.next()) == Some("search")
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn remove_suffix(text: &str, suffix: &str) -> String {
    text.strip_suffix(suffix).unwrap_or(text).to_owned()
}

fn attr_or_null(element: ElementRef<'_>, name: &str) -> Option<String> {
    let raw = element.attr(name)?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(raw.to_owned())
}

fn abs_attr(element: ElementRef<'_>, name: &str, base: &Url) -> Option<String> {
    let raw = element.attr(name)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(Into::into)
}

fn find_cid(doc: &Html) -> Option<String> {
    let selector = parse_selector("script").ok()?;
    let regex = CID_RE.as_ref()?;
    doc.select(&selector).find_map(|script| {
        let data = script.text().collect::<String>();
        regex
            .captures(&data)
            .and_then(|captures| captures.get(1))
            .map(|value| value.as_str().to_owned())
    })
}

fn parse_cards(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = parse_selector(CARD_SELECTOR)?;
    let images = parse_selector("img")?;
    let links: Vec<ElementRef<'_>> = doc
        .select(&cards)
        .filter(|link| {
            link.attr("href")
                .is_some_and(|href| href.contains("/gals/"))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for link in &links {
        let image = link
            .select(&images)
            .next()
            .ok_or_else(|| SourceError::Other("Gallery card without an image".to_owned()))?;
        let alt = attr_or_null(image, "alt")
            .ok_or_else(|| SourceError::Other("Gallery image without alt text".to_owned()))?;
        let tid = link.attr("data-tid").unwrap_or_default();
        let suffix = format!(" {}", tid.split('_').next().unwrap_or_default());
        let title = remove_suffix(&alt, &suffix);
        let href = link.attr("href").unwrap_or_default();
        let url = base
            .join(href)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let thumbnail_url =
            abs_attr(image, "data-src", base).or_else(|| abs_attr(image, "src", base));
        if seen.insert(url.path().to_owned()) {
            mangas.push(SManga {
                url: url.path().to_owned(),
                title: Some(title),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: links.len() >= PAGE_SIZE,
    })
}

fn has_child_icon(link: ElementRef<'_>, class: &str) -> bool {
    link.children().filter_map(ElementRef::wrap).any(|child| {
        child.value().name() == "i"
            && child
                .attr("class")
                .is_some_and(|classes| classes.split_whitespace().any(|token| token == class))
    })
}

struct Details {
    models: Vec<(String, String)>,
    channel: Option<(String, String)>,
    genre: Vec<String>,
    photos: usize,
}

fn parse_details(doc: &Html, base: &Url) -> Result<Details, SourceError> {
    let tags = parse_selector(TAG_SELECTOR)?;
    let mut models = Vec::new();
    let mut channel = None;
    let mut genre = Vec::new();
    for link in doc.select(&tags) {
        let text = jsoup_text(link);
        let href = abs_attr(link, "href", base).unwrap_or_default();
        if has_child_icon(link, "icon-mod") {
            models.push((text, href));
        } else if has_child_icon(link, "icon-cat2") {
            if channel.is_none() {
                channel = Some((text, href));
            }
        } else if has_child_icon(link, "icon-tag2-1") {
            genre.push(text);
        }
    }
    Ok(Details {
        models,
        channel,
        genre,
        photos: doc.select(&parse_selector(PAGE_SELECTOR)?).count(),
    })
}

fn parse_search_words(query: &str) -> String {
    let trimmed = query.trim();
    WHITESPACE_RE.as_ref().map_or_else(
        || trimmed.to_owned(),
        |regex| regex.split(trimmed).collect::<Vec<_>>().join("-"),
    )
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for NakedPics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: vec!["Most popular".to_owned(), "Newest".to_owned()],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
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
        let url = Self::site_url(&["popular"])?;
        self.get_listing(url, page, false).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::site_url(&["recent"])?;
        self.get_listing(url, page, false).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let newest = select_state(filters, 0) == 1;
        if !query.trim().is_empty() {
            let url = Self::site_url(&["search", &parse_search_words(query)])?;
            return self.get_listing(url, page, newest).await;
        }
        if newest {
            let url = Self::site_url(&["recent"])?;
            return self.get_listing(url, page, false).await;
        }
        let url = Self::site_url(&["popular"])?;
        self.get_listing(url, page, false).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let title_selector = parse_selector("h1[itemprop=\"name\"]")?;
        let title = doc
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("No title in the gallery".to_owned()))?;
        let details = parse_details(&doc, &base)?;
        let thumbnail_url = manga.thumbnail_url.clone().or_else(|| {
            doc.select(&parse_selector(PAGE_SELECTOR).ok()?)
                .next()?
                .select(&parse_selector("img").ok()?)
                .next()
                .and_then(|image| abs_attr(image, "itemprop", &base))
        });
        let status = 2;
        let gallery = SManga {
            url: manga.url.clone(),
            title: Some(title),
            artist: details.channel.as_ref().map(|(text, _)| text.clone()),
            author: if details.models.is_empty() {
                None
            } else {
                Some(
                    details
                        .models
                        .iter()
                        .map(|(text, _)| text.clone())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            },
            description: build_description(
                details.photos,
                &details.models,
                details.channel.as_ref(),
            ),
            genre: if details.genre.is_empty() {
                None
            } else {
                Some(details.genre.join(", "))
            },
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        };
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Gallery".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: gallery,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let photos = parse_selector(PAGE_SELECTOR)?;
        let mut pages = Vec::new();
        for (index, link) in doc.select(&photos).enumerate() {
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    abs_attr(link, "href", &base)
                        .ok_or_else(|| SourceError::Other("Photo without a link".to_owned()))?,
                ),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => return Err(SourceError::Unsupported),
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_urls_end_with_a_slash() {
        assert_eq!(
            NakedPics::site_url(&["popular"]).unwrap().as_str(),
            "https://hotnakedwomen.com/popular/"
        );
        assert_eq!(
            NakedPics::site_url(&["search", "love-me"])
                .unwrap()
                .as_str(),
            "https://hotnakedwomen.com/search/love-me/"
        );
    }

    #[test]
    fn search_words_are_joined_by_dashes() {
        assert_eq!(parse_search_words("  sunny   leone "), "sunny-leone");
        assert_eq!(parse_search_words("love"), "love");
    }

    #[test]
    fn cards_take_the_title_from_the_alt_and_the_slug_from_the_link() {
        let html = concat!(
            "<html><body><div itemprop=\"associatedMedia\">",
            "<a href=\"/gals/a-1/\" data-tid=\"32551859_16525024\">",
            "<img src=\"/style/img/pixel.png\" data-src=\"https://cdn/x.jpg\" alt=\"Some title 32551859\">",
            "</a></div>",
            "</body></html>",
        );
        let doc = Html::parse_document(html);
        let base = Url::parse(BASE_URL).unwrap();
        let page = parse_cards(&doc, &base).unwrap();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/gals/a-1/");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("Some title")
        );
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://cdn/x.jpg")
        );
        assert!(!page.has_next_page);
    }

    #[test]
    fn gallery_rows_need_a_site_gallery_path() {
        let base = Url::parse(BASE_URL).unwrap();
        let row: GalleryDto = serde_json::from_str(
            r#"{"g_url":"/gals/a/","desc":"Some title 42","t_url_460":"https://cdn/t.jpg","gid":"42"}"#,
        )
        .unwrap();
        let manga = row.to_smanga(&base).unwrap();
        assert_eq!(manga.url, "/gals/a/");
        assert_eq!(manga.title.as_deref(), Some("Some title"));
        let other: GalleryDto = serde_json::from_str(
            r#"{"g_url":"https://elsewhere/gals/a/","desc":"x","t_url_460":"y","gid":"1"}"#,
        )
        .unwrap();
        assert!(other.to_smanga(&base).is_none());
    }

    #[test]
    fn cid_is_read_from_the_page_script() {
        let doc = Html::parse_document(
            "<html><head><script>var CID = \"sunny+leone\";</script></head></html>",
        );
        assert_eq!(find_cid(&doc).as_deref(), Some("sunny+leone"));
    }
}
