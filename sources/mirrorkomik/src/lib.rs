mod dto;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::TimeZone;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{LoadMoreDto, primitive_text};
use crate::html::{
    abs_url, attr_or_null, base_url, doc_base_url, image_url, jsoup_text, manga_path, selector,
    strip_domain, text_or_null,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub(crate) const BASE_URL: &str = "https://mirrorkomik.info";
const SOURCE_ID: i64 = 6_916_717_115_805_451_393;

const TYPES: &[(&str, &str)] = &[
    ("Semua", "Komik"),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
];

pub struct MirrorKomik {
    info: SourceInfo,
    net: Net,
    next_pages: Mutex<HashMap<String, (Vec<SManga>, LoadMoreDto)>>,
}

fn page_key(url: &Url, page: i32) -> String {
    format!("{url}#{page}")
}

fn type_url(kind: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/loadmore-type"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs_mut().append_pair("type", kind);
    Ok(url)
}

fn search_url(query: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/loadmore-search"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs_mut().append_pair("keyword", query);
    Ok(url)
}

fn parse_cards(fragment: &str) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_fragment(fragment);
    let base = base_url()?;
    let cards = selector("a.komik-card, .bsx > a")?;
    let titles = selector("h3, .tt")?;
    let images = selector("img")?;
    let mut mangas = Vec::new();
    for link in doc.select(&cards) {
        let title = link
            .select(&titles)
            .next()
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        mangas.push(SManga {
            url: manga_path(&abs_url(&base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: link
                .select(&images)
                .next()
                .and_then(|image| image_url(&base, image)),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn labelled_span<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let blocks = selector(".fmed")?;
    let bold = selector("b")?;
    let spans = selector("span")?;
    let needle = label.to_lowercase();
    for block in doc.select(&blocks) {
        if block
            .select(&bold)
            .any(|element| jsoup_text(element).to_lowercase().contains(&needle))
        {
            return Ok(block.select(&spans).next());
        }
    }
    Ok(None)
}

fn imptdt_child<'a>(
    doc: &'a Html,
    label: &str,
    child_css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let items = selector(".tsinfo .imptdt")?;
    let children = selector(child_css)?;
    let needle = label.to_lowercase();
    for item in doc.select(&items) {
        if jsoup_text(item).to_lowercase().contains(&needle) {
            return Ok(item.select(&children).next());
        }
    }
    Ok(None)
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.entry-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let title = jsoup_text(title);
    let title = title
        .strip_suffix(" Bahasa Indonesia")
        .map_or_else(|| title.clone(), str::to_owned);
    let mut genres: Vec<String> = doc.select(&selector(".mgen a")?).map(jsoup_text).collect();
    if let Some(kind) = imptdt_child(doc, "Type", "a")?.and_then(text_or_null) {
        genres.push(kind);
    }
    let status = imptdt_child(doc, "Status", "i")?
        .map(|element| jsoup_text(element).to_lowercase())
        .map_or(0, |text| match text.as_str() {
            "ongoing" => 1,
            "completed" => 2,
            "hiatus" => 3,
            _ => 0,
        });
    Ok(SManga {
        title: Some(title),
        thumbnail_url: doc
            .select(&selector(".thumb img")?)
            .next()
            .and_then(|image| image_url(base, image)),
        description: doc
            .select(&selector(".entry-content[itemprop='description']")?)
            .next()
            .and_then(text_or_null),
        author: labelled_span(doc, "Author")?.and_then(text_or_null),
        genres: genres.clone(),
        original_language: imptdt_child(doc, "Type", "a")?
            .and_then(text_or_null)
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        genre: Some(genres.join(", ")),
        status,
        ..SManga::default()
    })
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Ok(date) = chrono::NaiveDate::parse_from_str(text.trim(), "%d %b %Y") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    chrono::Utc.from_utc_datetime(&midnight).timestamp_millis() - 7 * 3_600_000
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let items = selector("#chapterlist li")?;
    let links = selector("a")?;
    let numbers = selector(".chapternum")?;
    let mut chapters = Vec::new();
    for item in doc.select(&items) {
        let link = item
            .select(&links)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let number = item
            .select(&numbers)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(number),
            ..SChapter::default()
        });
    }
    if let Some(first) = chapters.first_mut() {
        let updated = labelled_span(doc, "Updated")?.map(jsoup_text);
        first.date_upload = parse_date(updated.as_deref());
    }
    Ok(chapters)
}

impl MirrorKomik {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MirrorKomik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MirrorKomik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            next_pages: Mutex::new(HashMap::new()),
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let encoded = Url::parse(&url).map_or_else(|_| url.clone(), |parsed| parsed.to_string());
        let response = self.net.send(Request::get(encoded)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn take_cached(&self, key: &str) -> Option<(Vec<SManga>, LoadMoreDto)> {
        self.next_pages
            .lock()
            .ok()
            .and_then(|mut map| map.remove(key))
    }

    fn store_cached(&self, key: String, mangas: Vec<SManga>, result: LoadMoreDto) {
        if let Ok(mut map) = self.next_pages.lock() {
            map.insert(key, (mangas, result));
        }
    }

    async fn fetch_page(
        &self,
        url: &Url,
        previous: Option<&LoadMoreDto>,
    ) -> Result<(Vec<SManga>, LoadMoreDto), SourceError> {
        let mut request_url = url.clone();
        if let Some(previous) = previous {
            let mut pairs = request_url.query_pairs_mut();
            if let Some(last_id) = previous.last_id.as_ref().and_then(primitive_text) {
                pairs.append_pair("last_id", &last_id);
            }
            if let Some(last_score) = previous.last_score.as_ref().and_then(primitive_text) {
                pairs.append_pair("last_score", &last_score);
            }
        }
        let request =
            Request::get(request_url.to_string()).header("X-Requested-With", "XMLHttpRequest");
        let body = self.net.send(request).await?.success()?.text();
        let result: LoadMoreDto = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("load more: {error}")))?;
        let mangas = match &result.html {
            Some(fragment) => parse_cards(fragment)?,
            None => Vec::new(),
        };
        Ok((mangas, result))
    }

    async fn finish_page(
        &self,
        url: &Url,
        page: i32,
        mangas: Vec<SManga>,
        result: LoadMoreDto,
    ) -> Result<MangasPage, SourceError> {
        if mangas.is_empty() || result.last_id.is_none() {
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let (next_mangas, next_result) = self.fetch_page(url, Some(&result)).await?;
        let has_next_page = !next_mangas.is_empty();
        if has_next_page {
            self.store_cached(page_key(url, page + 1), next_mangas, next_result);
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_more(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        if let Some((mangas, result)) = self.take_cached(&page_key(url, page)) {
            return self.finish_page(url, page, mangas, result).await;
        }
        let mut previous: Option<LoadMoreDto> = None;
        let mut index = 1;
        while index <= page {
            let (mangas, result) = self.fetch_page(url, previous.as_ref()).await?;
            if index == page {
                return self.finish_page(url, page, mangas, result).await;
            }
            if mangas.is_empty() || result.last_id.is_none() {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            }
            previous = Some(result);
            index += 1;
        }
        Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        })
    }
}

#[async_trait]
impl Source for MirrorKomik {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filter diabaikan saat mencari dengan teks. Genre diutamakan daripada tipe."
                    .to_owned(),
            },
            Filter::Select {
                name: "Tipe".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_document(BASE_URL.to_owned()).await?;
        let items = selector(".serieslist.pop li")?;
        let links = selector(".leftseries h2 a")?;
        let images = selector("img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&items) {
            let link = item
                .select(&links)
                .next()
                .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?;
            mangas.push(SManga {
                url: manga_path(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: item
                    .select(&images)
                    .next()
                    .and_then(|image| image_url(&base, image)),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.load_more(&type_url("Komik")?, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.is_empty() {
            let mut kind = "Komik";
            for change in filters {
                if change.position == 1
                    && let Some(state) = change
                        .select_state
                        .and_then(|state| usize::try_from(state).ok())
                    && let Some((_, value)) = TYPES.get(state)
                {
                    kind = value;
                }
            }
            type_url(kind)?
        } else {
            search_url(query)?
        };
        self.load_more(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_document(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let path =
            Url::parse(&response.url).map_or_else(|_| String::new(), |url| url.path().to_owned());
        if path == "/login" {
            return Err(SourceError::Other("Log in via WebView to read.".to_owned()));
        }
        let token = {
            let doc = Html::parse_document(&response.text());
            doc.select(&selector("#thisch")?)
                .next()
                .and_then(|element| attr_or_null(element, "data-token"))
                .ok_or_else(|| SourceError::Other("missing chapter token".to_owned()))?
        };
        let request = Request::get(format!("{BASE_URL}/chapter/listchap,{token}"))
            .header("X-Requested-With", "XMLHttpRequest");
        let body = self.net.send(request).await?.success()?.text();
        let images: Vec<String> = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("chapter list: {error}")))?;
        Ok(images
            .into_iter()
            .filter(|url| !url.contains("/public/img/") || url.contains("/public/img/Users/"))
            .map(|url| {
                if url.contains("/media/") {
                    format!(
                        "https://i0.wp.com/{}",
                        url.split_once("://").map_or(url.as_str(), |(_, rest)| rest)
                    )
                } else {
                    url
                }
            })
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_urls_match_the_listing_endpoint() {
        assert_eq!(
            type_url("Komik").unwrap().as_str(),
            "https://mirrorkomik.info/loadmore-type?type=Komik"
        );
    }

    #[test]
    fn search_urls_encode_the_keyword() {
        assert_eq!(
            search_url("love").unwrap().as_str(),
            "https://mirrorkomik.info/loadmore-search?keyword=love"
        );
    }

    #[test]
    fn dates_use_the_jakarta_zone() {
        assert_eq!(parse_date(Some("22 Dec 2025")), 1_766_336_400_000);
        assert_eq!(parse_date(Some("nope")), 0);
    }

    #[test]
    fn chapter_filter_drops_ads() {
        let keep = |url: &str| !url.contains("/public/img/") || url.contains("/public/img/Users/");
        assert!(!keep("https://x/public/img/ads/a.png"));
        assert!(keep("https://x/public/img/Users/a.png"));
        assert!(keep("https://x/media/a.webp"));
    }
}
