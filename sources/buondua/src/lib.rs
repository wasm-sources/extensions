#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::LazyLock;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://buondua.com";
const SOURCE_ID: i64 = 1_435_103_006_121_310_663;
const PREF_SPLIT_PAGES: &str = "pref_split_pages";
const DEFAULT_SPLIT_PAGES: bool = true;
const PAGE_SIZE: i32 = 20;
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;
const TAG_POSITION: i32 = 2;

static TITLE_PAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r" - \( Page [0-9]+ / [0-9]+ \)").ok());

pub struct Buondua {
    info: SourceInfo,
    net: Net,
    split_pages: Mutex<bool>,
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

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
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

fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let rows = selector(".blog > div")?;
    let links = selector(".item-content .item-link")?;
    let images = selector("img")?;
    let mangas = doc
        .select(&rows)
        .filter_map(|row| {
            let link = row.select(&links).next()?;
            Some(SManga {
                thumbnail_url: row
                    .select(&images)
                    .next()
                    .map(|image| abs_url(base, image, "src")),
                title: Some(jsoup_text(link)).filter(|title| !title.is_empty()),
                url: Url::parse(&abs_url(base, link, "href"))
                    .map_or_else(|_| String::new(), |url| strip_domain(&url)),
                ..SManga::default()
            })
        })
        .collect();
    let next = selector(".pagination-next:not([disabled])")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let rich = |element: Option<ElementRef<'_>>| element.map(jsoup_text);
    let title = rich(doc.select(&selector(".article-header")?).next())
        .map(|title| {
            TITLE_PAGE_RE.as_ref().map_or_else(
                || title.clone(),
                |regex| regex.replace_all(&title, "").into_owned(),
            )
        })
        .map_or_default(|title| title.trim().to_owned());
    let info = rich(doc.select(&selector(".article-info > strong")?).next())
        .map_or_default(|text| text.replace("Buondua", "").trim().to_owned());
    let password = elements_text(doc.select(&selector("code")?));
    let links = selector(".article-links a[href]")?;
    let downloads = doc
        .select(&links)
        .map(|link| {
            format!(
                "[{}]({})",
                jsoup_text(link),
                link.attr("href").unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut description = String::new();
    if !info.is_empty() {
        description.push_str(&info);
    }
    if !downloads.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str(&downloads);
    }
    if !password.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str(&password);
    }
    let tag_selector = selector(".tags > .tag")?;
    let genre = doc
        .select(&selector(".article-tags")?)
        .next()
        .map(|tags| {
            tags.select(&tag_selector)
                .map(|tag| {
                    let text = jsoup_text(tag);
                    text.split_once('#')
                        .map_or_else(|| text.clone(), |(_, rest)| rest.to_owned())
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|genre| !genre.trim().is_empty());
    Ok(SManga {
        title: Some(title).filter(|title| !title.is_empty()),
        description: Some(description.trim().to_owned()).filter(|text| !text.is_empty()),
        genre,
        ..SManga::default()
    })
}

fn last_page(doc: &Html, base: &Url) -> Result<i32, SourceError> {
    let navs = selector("nav.pagination:first-of-type")?;
    let next = selector("a.pagination-next")?;
    let page = doc
        .select(&navs)
        .next()
        .and_then(|nav| nav.select(&next).last())
        .map(|link| abs_url(base, link, "href"))
        .filter(|href| href.starts_with("http"))
        .and_then(|href| Url::parse(&href).ok())
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "page")
                .and_then(|(_, value)| value.parse::<i32>().ok())
        });
    Ok(page.unwrap_or(1))
}

fn chapter_date(doc: &Html) -> Result<i64, SourceError> {
    Ok(doc
        .select(&selector(".article-info > small")?)
        .next()
        .map(jsoup_text)
        .map_or(0, |date| parse_date(&date)))
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDateTime::parse_from_str(raw.trim(), "%H:%M %d-%m-%Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    offset
        .from_local_datetime(&date)
        .single()
        .map_or(0, |instant| instant.timestamp_millis())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn parse_chapters(doc: &Html, base: &Url, split_pages: bool) -> Result<Vec<SChapter>, SourceError> {
    let date_upload = chapter_date(doc)?;
    if !split_pages {
        return Ok(vec![SChapter {
            chapter_number: 0.0,
            url: strip_domain(base),
            name: "Gallery".to_owned(),
            date_upload,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }]);
    }
    let last = last_page(doc, base)?;
    Ok((1..=last)
        .rev()
        .map(|page| SChapter {
            url: page_url(base, page),
            name: format!("Page {page}"),
            chapter_number: page as f32,
            date_upload,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        })
        .collect())
}

fn page_url(base: &Url, page: i32) -> String {
    let mut url = base.clone();
    url.query_pairs_mut()
        .clear()
        .append_pair("page", &page.to_string());
    strip_domain(&url)
}

impl Buondua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Buon Dua".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Buon Dua ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            split_pages: Mutex::new(DEFAULT_SPLIT_PAGES),
        }
    }

    fn split_pages(&self) -> bool {
        self.split_pages
            .lock()
            .map_or(DEFAULT_SPLIT_PAGES, |value| *value)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.split_pages();
        vec![Preference::SwitchPreference {
            key: Some(PREF_SPLIT_PAGES.to_owned()),
            title: Some("Split into multiple pages".to_owned()),
            summary: Some(if current {
                "Multiple pages".to_owned()
            } else {
                "Single gallery".to_owned()
            }),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: DEFAULT_SPLIT_PAGES,
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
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

    async fn page_list_page(&self, url: &str) -> Result<Vec<String>, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        page_images(&doc, &base)
    }
}

fn page_images(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let images = selector(".article-fulltext img")?;
    Ok(doc
        .select(&images)
        .map(|image| abs_url(base, image, "src"))
        .collect())
}

#[async_trait]
impl Source for Buondua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Text {
                name: "Tag ID".to_owned(),
                default: String::new(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(split) = value
            && let Ok(mut current) = self.split_pages.lock()
        {
            *current = split;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let start = PAGE_SIZE * (page - 1);
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/hot?start={start}"))
            .await?;
        parse_mangas_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let start = PAGE_SIZE * (page - 1);
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/?start={start}")).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let start = PAGE_SIZE * (page - 1);
        let tag = filters
            .iter()
            .find(|change| change.position == TAG_POSITION)
            .and_then(|change| change.text_state.clone())
            .unwrap_or_default();
        if query.is_empty() && tag.is_empty() {
            return self.popular(page).await;
        }
        let url = if query.is_empty() {
            format!("{BASE_URL}/tag/{tag}&start={start}")
        } else {
            format!("{BASE_URL}/?search={query}&start={start}")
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
        let mut details = parse_details(&doc)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc, &base, self.split_pages())?,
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
        let url = format!("{BASE_URL}{}", chapter.url);
        let (mut urls, last, base) = {
            let (doc, base) = self.get_doc(&url).await?;
            let urls = page_images(&doc, &base)?;
            let split = self.split_pages();
            let last = if split { 1 } else { last_page(&doc, &base)? };
            (urls, last, base)
        };
        for page in 2..=last {
            let page_url = format!("{BASE_URL}{}", page_url(&base, page));
            urls.extend(self.page_list_page(&page_url).await?);
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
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
    use super::{page_url, parse_date};
    use url::Url;

    #[test]
    fn chapter_dates_use_the_host_timezone() {
        assert_eq!(parse_date("17:12 27-08-2025"), 1_756_289_520_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn page_urls_replace_the_query() {
        let base = Url::parse("https://buondua.com/post-slug").unwrap();
        assert_eq!(page_url(&base, 11), "/post-slug?page=11");
        let base = Url::parse("https://buondua.com/post-slug?page=3").unwrap();
        assert_eq!(page_url(&base, 1), "/post-slug?page=1");
    }
}
