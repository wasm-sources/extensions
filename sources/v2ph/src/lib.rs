#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.v2ph.com";
const SOURCE_ID: i64 = 4_511_819_378_822_109_646;
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

const CATEGORY_POSITION: i32 = 3;
const COUNTRY_POSITION: i32 = 4;

const CATEGORIES: &[(&str, &str)] = &[
    ("None", ""),
    ("Sexy", "sexy-girls"),
    ("Goddess", "nvshen"),
    ("Short hair", "short-hair"),
    ("Pure", "pure"),
    ("Lingerie", "underwear-beauty"),
    ("Magazine", "magazine"),
    ("Sexy Models", "glamour-models"),
    ("Legs", "beautiful-legs"),
    ("Japanese", "japanese-girls"),
    ("Quality", "best-quality"),
    ("Outside", "outside"),
    ("Bikini", "bikini-girls"),
];

const COUNTRIES: &[(&str, &str)] = &[
    ("None", ""),
    ("China", "china"),
    ("Japan", "japan"),
    ("Korea", "south-korea"),
    ("Taiwan", "taiwan"),
    ("Thailand", "thailand"),
    ("Europe and America", "europe"),
];

pub struct V2ph {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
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

fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, _)) = value.split_once(':')
        && !scheme.is_empty()
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return value.to_owned();
    }
    let mut origin = format!(
        "{}://{}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    );
    if let Some(port) = base.port() {
        origin.push(':');
        origin.push_str(&port.to_string());
    }
    let relative = value.strip_prefix("./").unwrap_or(value);
    if relative.starts_with('/') {
        return format!("{origin}{relative}");
    }
    let directory = base
        .path()
        .rsplit_once('/')
        .map_or("/", |(directory, _)| directory);
    format!("{origin}{directory}/{relative}")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_selector) = Selector::parse("base[href]")
        && let Some(base_element) = doc.select(&base_selector).next()
        && let Some(href) = base_element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn strip_domain(url: &Url) -> String {
    let mut out = url.path().to_owned();
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn percent_encode(out: &mut String, ch: char) {
    let mut buffer = [0u8; 4];
    for byte in ch.encode_utf8(&mut buffer).as_bytes() {
        let _formatted = std::fmt::Write::write_fmt(out, format_args!("%{byte:02X}"));
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' | '#' | '<' | '>' | '&' | '=' | '%' => percent_encode(&mut out, ch),
            ch if ch.is_whitespace() || (u32::from(ch)) < 0x20 || ch == '\u{7f}' => {
                percent_encode(&mut out, ch);
            }
            ch => out.push(ch),
        }
    }
    out
}

fn option_value(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok());
    options
        .get(state.unwrap_or(0))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn next_page(doc: &Html) -> Result<bool, SourceError> {
    let links = selector("ul.pagination li.page-item a")?;
    Ok(doc
        .select(&links)
        .any(|link| jsoup_text(link).to_lowercase().contains("next")))
}

fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector(".albums-list .card")?;
    let mangas = doc
        .select(&cards)
        .filter_map(|card| manga_from_element(card, base))
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: next_page(doc)?,
    })
}

fn latest_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("#latest-albums-title ~ .albums-list .card")?;
    let mangas = doc
        .select(&cards)
        .filter_map(|card| manga_from_element(card, base))
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: next_page(doc)?,
    })
}

fn manga_from_element(card: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link_selector = Selector::parse("a.media-cover").ok()?;
    let link = card.select(&link_selector).next()?;
    let title_selector = Selector::parse(".card-body h6 a").ok()?;
    let title = card.select(&title_selector).next()?;
    let image_selector = Selector::parse(".card-cover img").ok()?;
    Some(SManga {
        url: strip_domain(&Url::parse(&abs_url(base, link, "href")).ok()?),
        title: Some(jsoup_text(title)).filter(|title| !title.is_empty()),
        thumbnail_url: card
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn next_element_sibling(term: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut sibling = term.next_sibling();
    while let Some(node) = sibling {
        if let Some(element) = ElementRef::wrap(node) {
            return Some(element);
        }
        sibling = node.next_sibling();
    }
    None
}

fn sibling_values<'a>(doc: &'a Html, label: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let terms = selector("dl dt")?;
    let label = label.to_lowercase();
    Ok(doc
        .select(&terms)
        .filter(|term| jsoup_text(*term).to_lowercase().contains(&label))
        .filter_map(|term| next_element_sibling(term))
        .filter(|element| element.value().name() == "dd")
        .collect())
}

fn tag_text(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    Ok(sibling_values(doc, label)?.first().copied().map(jsoup_text))
}

fn tag_links(doc: &Html, label: &str) -> Result<Vec<String>, SourceError> {
    let links = selector("a")?;
    Ok(sibling_values(doc, label)?
        .into_iter()
        .flat_map(|value| value.select(&links).map(jsoup_text).collect::<Vec<_>>())
        .collect())
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_selector = selector("h1")?;
    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("title not found".to_owned()))?;
    let image_selector = selector(r#"[property="og:image"]"#)?;
    let thumbnail = doc
        .select(&image_selector)
        .next()
        .map(|image| abs_url(base, image, "content"));
    let author = tag_links(doc, "Vendor")?.into_iter().next();
    let artist = tag_links(doc, "Model")?.into_iter().next();
    let genre = tag_links(doc, "Tags")?.join(", ");
    let photos = tag_text(doc, "Photos")?;
    let intro = doc
        .select(&selector(".album-intro")?)
        .next()
        .map(jsoup_text);
    let mut description = String::new();
    if let Some(count) = photos {
        description.push_str("Photos: ");
        description.push_str(&count);
        description.push_str("\n\n");
    }
    if let Some(intro) = intro {
        description.push_str(&intro);
    }
    Ok(SManga {
        url: strip_domain(base),
        title: Some(title),
        thumbnail_url: thumbnail,
        author,
        artist,
        genre: Some(genre).filter(|genre| !genre.is_empty()),
        description: Some(description.trim().to_owned()).filter(|text| !text.is_empty()),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let date = tag_text(doc, "Date")?;
    Ok(vec![SChapter {
        name: "Gallery".to_owned(),
        url: strip_domain(base),
        date_upload: date.as_deref().map_or(0, parse_date),
        chapter_number: -1.0,
        scanlator: None,
        memo: Map::new(),
        ..Default::default()
    }])
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| offset.from_local_datetime(&naive).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn check_paywall(url: &Url) -> Result<(), SourceError> {
    if url.path().starts_with("/user/") {
        return Err(SourceError::Other(
            "This album requires a V2PH premium account. Open in WebView to upgrade.".to_owned(),
        ));
    }
    Ok(())
}

impl V2ph {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "V2PH".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("V2PH ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let parsed = Url::parse(url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        check_paywall(&parsed)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn page_urls(&self, url: &str) -> Result<Vec<String>, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        if !response.is_success() {
            return Ok(Vec::new());
        }
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let images = selector(".photos-list img")?;
        Ok(doc
            .select(&images)
            .map(|image| abs_url(&base, image, "src"))
            .collect())
    }
}

#[async_trait]
impl Source for V2ph {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Note: Text Search ignores the filters below.".to_owned(),
            },
            Filter::Header {
                name: "If both Category and Country are set, Category takes precedence.".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Country".to_owned(),
                values: COUNTRIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/category/best-quality?page={page}"))
            .await?;
        parse_mangas_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/?page={page}")).await?;
        latest_mangas_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            let category = option_value(filters, CATEGORY_POSITION, CATEGORIES);
            let country = option_value(filters, COUNTRY_POSITION, COUNTRIES);
            if category.is_empty() && country.is_empty() {
                format!("{BASE_URL}/category/best-quality?page={page}")
            } else if category.is_empty() {
                format!("{BASE_URL}/country/{country}?page={page}")
            } else {
                format!("{BASE_URL}/category/{category}?page={page}")
            }
        } else {
            format!("{BASE_URL}/search/?q={}&page={page}", query_encode(query))
        };
        let (doc, base) = self.get_doc(&url).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut manga = parse_details(&doc, &base)?;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: parse_chapters(&doc, &base)?,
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
        let (images, photos, is_guest) = {
            let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
            let images = selector(".photos-list img")?;
            let urls: Vec<String> = doc
                .select(&images)
                .map(|image| abs_url(&base, image, "src"))
                .collect();
            let photos = tag_text(&doc, "Photos")?
                .and_then(|count| count.parse::<i32>().ok())
                .unwrap_or(0);
            let guest = selector(r#"a[href*="/login"], a[href*="/register"]"#)?;
            (urls, photos, doc.select(&guest).next().is_some())
        };
        if is_guest && photos > 20 {
            return Err(SourceError::Other(
                "V2PH Session expired. Please log in via WebView to view more than 20 images."
                    .to_owned(),
            ));
        }
        let mut pages: Vec<Page> = images
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect();
        let max_page = (photos + 9) / 10;
        let separator = if chapter.url.contains('?') { '&' } else { '?' };
        for extra in 2..=max_page {
            let url = format!("{BASE_URL}{}{separator}page={extra}", chapter.url);
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.extend(self.page_urls(&url).await?.into_iter().map(|image| Page {
                index,
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            }));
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
        let url = page
            .image_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self.fetch_to_file(url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_date, query_encode, resolve_url};
    use url::Url;

    #[test]
    fn dates_use_the_host_timezone() {
        assert_eq!(parse_date("2024-01-02"), 1_704_128_400_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn queries_encode_spaces() {
        assert_eq!(query_encode("Love Story"), "Love%20Story");
    }

    #[test]
    fn scheme_relative_covers_keep_their_scheme() {
        let base = Url::parse("https://www.v2ph.com/album/x.html").unwrap();
        assert_eq!(
            resolve_url(&base, "//cdn.v2ph.com/album/a.jpg"),
            "https://cdn.v2ph.com/album/a.jpg"
        );
        assert_eq!(
            resolve_url(&base, "/album/y.html"),
            "https://www.v2ph.com/album/y.html"
        );
    }
}
