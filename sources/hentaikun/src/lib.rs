mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, own_text, parse_selector, select_first};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 2_420_370_334_023_011_697;
const BASE_URL: &str = "https://hentaikun.com";
const SEARCH_TYPES: &[(&str, &str)] = &[
    ("Title", "title"),
    ("Artist", "artist"),
    ("Category", "category"),
    ("Translator", "translator"),
];

pub struct HentaiKun {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl HentaiKun {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiKun".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiKun ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_document(&self, url: &str, chapter: bool) -> Result<(Html, Url), SourceError> {
        let mut request = Request::get(url);
        if chapter && let Some(cookie) = chapter_cookie(url) {
            request = request.header("Cookie", cookie);
        }
        let response = self.net.send(request).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn fetch_listing(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let suffix = page_suffix(page);
        let (document, base) = self
            .get_document(&format!("{BASE_URL}/{path}{suffix}"), false)
            .await?;
        Ok(MangasPage {
            mangas: parse_table_listing(&document, &base)?,
            has_next_page: select_first(&document, "ul.pagination li[aria-label=Next]")?.is_some(),
        })
    }
}

#[async_trait]
impl Source for HentaiKun {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing("manga/manga-list/most-viewed/", page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing("manga/manga-list/last-updated/", page)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.popular(page).await;
        }
        let search_type = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| SEARCH_TYPES.get(state))
            .map_or("title", |(_, value)| *value);
        let encoded_query = encode_path(query.trim());
        let suffix = page_suffix(page);
        let url = format!("{BASE_URL}/manga/search/{search_type}/{encoded_query}/{suffix}");
        let (document, base) = self.get_document(&url, false).await?;
        let has_next_page = select_first(&document, "ul.pagination li[aria-label=Next]")?.is_some();
        let mangas = if select_first(&document, "table.table-striped")?.is_some() {
            parse_table_listing(&document, &base)?
        } else {
            parse_gallery_listing(&document, &base)?
        };
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Search by".to_owned(),
            values: SEARCH_TYPES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self
            .get_document(&format!("{BASE_URL}{}", manga.url), false)
            .await?;
        Ok(MangaUpdate {
            manga: parse_details(&document, &base)?,
            chapters: parse_chapters(&document, &base)?,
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
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, _) = self
            .get_document(&format!("{BASE_URL}{}", chapter.url), true)
            .await?;
        let script_selector = parse_selector("script")?;
        let data = document
            .select(&script_selector)
            .map(|script| script.text().collect::<String>())
            .find(|text| text.contains("var jsondata="))
            .ok_or_else(|| {
                SourceError::Other("Could not find any images for this chapter.".to_owned())
            })?;
        let json = data
            .split_once("var jsondata=")
            .map_or(data.as_str(), |(_, rest)| rest)
            .split(';')
            .next()
            .unwrap_or_default();
        let images: Vec<String> =
            serde_json::from_str(json).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(images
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
}

fn chapter_cookie(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let segments = parsed
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    if segments.first().copied() != Some("manga") || segments.len() < 4 {
        return None;
    }
    Some(format!("{}/{}=2", *segments.get(2)?, *segments.get(3)?))
}

fn parse_table_listing(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let row_selector = parse_selector("table.table-striped tr:not(.danger)")?;
    let anchor_selector = parse_selector("td:first-child a")?;
    let mut mangas = Vec::new();
    for row in document.select(&row_selector) {
        let Some(anchor) = row.select(&anchor_selector).next() else {
            continue;
        };
        let title_html = anchor.attr("title").unwrap_or_default();
        let thumbnail_url = fragment_image(title_html, base);
        mangas.push(listing_manga(base, anchor, thumbnail_url));
    }
    Ok(mangas)
}

fn parse_gallery_listing(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let div_selector = parse_selector("div.thumbnail[id^='galary-']")?;
    let anchor_selector = parse_selector("div.overlay a")?;
    let image_selector = parse_selector("img.img-responsive")?;
    let mut mangas = Vec::new();
    for div in document.select(&div_selector) {
        let Some(anchor) = div.select(&anchor_selector).next() else {
            continue;
        };
        let thumbnail_url = div
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(listing_manga(base, anchor, thumbnail_url));
    }
    Ok(mangas)
}

fn listing_manga(base: &Url, anchor: ElementRef<'_>, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url: strip_domain(&abs_url(base, anchor, "href")),
        title: Some(jsoup_text(anchor)),
        thumbnail_url,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn fragment_image(html: &str, base: &Url) -> Option<String> {
    let fragment = Html::parse_fragment(html);
    let selector = parse_selector("img").ok()?;
    fragment
        .select(&selector)
        .next()
        .map(|image| abs_url(base, image, "src"))
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = select_first(document, "div.single_title h1")?
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Title not found".to_owned()))?;
    let thumbnail_url = select_first(document, "meta[property='og:image']")?
        .map(|meta| abs_url(base, meta, "content"));
    let author = h2_links(document, "Artist")?;
    let mut genres = Vec::new();
    if let Some(category) = h2_links(document, "Category")? {
        genres.push(category);
    }
    let tag_selector = parse_selector("div.desc a[href*='/tag/'] span.label-danger")?;
    genres.extend(document.select(&tag_selector).map(jsoup_text));
    let author = author.filter(|author| !author.is_empty());
    let genre = Some(genres.join(", ")).filter(|genre| !genre.is_empty());
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        thumbnail_url,
        artist: None,
        author,
        description: None,
        genre,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn h2_links(document: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let h2_selector = parse_selector("h2")?;
    let strong_selector = parse_selector("strong")?;
    let link_selector = parse_selector("a")?;
    for heading in document.select(&h2_selector) {
        let matches = heading
            .select(&strong_selector)
            .next()
            .is_some_and(|strong| {
                own_text(strong)
                    .to_lowercase()
                    .contains(&label.to_lowercase())
            });
        if !matches {
            continue;
        }
        let links = heading
            .select(&link_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        if links.is_empty() {
            return Ok(None);
        }
        return Ok(Some(links));
    }
    Ok(None)
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector("table a.readchap")?;
    let date_selector = parse_selector("td:last-child h6")?;
    let mut chapters = Vec::new();
    for anchor in document.select(&selector) {
        let name = {
            let text = jsoup_text(anchor);
            if text.is_empty() {
                "Chapter".to_owned()
            } else {
                text
            }
        };
        let row = anchor
            .ancestors()
            .filter_map(ElementRef::wrap)
            .find(|element| element.value().name() == "tr");
        let date_text = row
            .and_then(|row| row.select(&date_selector).next())
            .map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, anchor, "href")),
            chapter_number: first_number(&name).unwrap_or(1.0),
            name,
            scanlator: None,
            date_upload: date_text.as_deref().map_or(0, parse_date),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn first_number(text: &str) -> Option<f32> {
    let chars: Vec<char> = text.chars().collect();
    let start = chars.iter().position(char::is_ascii_digit)?;
    let mut end = start;
    while end < chars.len() && chars.get(end)?.is_ascii_digit() {
        end += 1;
    }
    if end + 1 < chars.len() && *chars.get(end)? == '.' && chars.get(end + 1)?.is_ascii_digit() {
        end += 1;
        while end < chars.len() && chars.get(end)?.is_ascii_digit() {
            end += 1;
        }
    }
    chars
        .get(start..end)?
        .iter()
        .collect::<String>()
        .parse()
        .ok()
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, "%d-%m-%Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn page_suffix(page: i32) -> String {
    if page > 1 {
        format!("{page}/")
    } else {
        String::new()
    }
}

fn strip_domain(url: &str) -> String {
    match url.split_once("://") {
        Some((_, rest)) => {
            let path = rest.find('/').map_or("/", |index| &rest[index..]);
            path.to_owned()
        }
        None => url.to_owned(),
    }
}

fn encode_path(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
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
            | b'@' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_come_from_the_title() {
        assert_eq!(first_number("Chapter 40"), Some(40.0));
        assert_eq!(first_number("Chapter 12.5"), Some(12.5));
        assert_eq!(first_number("Read"), None);
    }

    #[test]
    fn dates_are_day_month_year() {
        let expected = Local
            .with_ymd_and_hms(2013, 12, 22, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_date("22-12-2013"), expected);
        assert_eq!(parse_date("2013-12-22"), 0);
    }

    #[test]
    fn chapter_cookies_name_the_chapter_folder() {
        assert_eq!(
            chapter_cookie(
                "https://hentaikun.com/manga/original-work/while-mommy-is-sleeping-1749/read/"
            ),
            Some("while-mommy-is-sleeping-1749/read=2".to_owned())
        );
        assert_eq!(
            chapter_cookie("https://hentaikun.com/manga/manga-list/"),
            None
        );
    }
}
