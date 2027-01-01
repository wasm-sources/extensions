#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tcbonepiecechapters.com";
const SOURCE_ID: i64 = 1_435_116_756_378_369_709;

static CARD: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("div.bg-card").ok());
static CARD_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("a[href].text-white").ok());
static IMAGE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());
static DETAIL: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("div.order-1").ok());
static DETAIL_IMAGE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());
static DETAIL_TITLE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("h1").ok());
static DETAIL_DESCRIPTION: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("p").ok());
static CHAPTER_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.grid a").ok());
static CHAPTER_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.font-bold:not(.flex)").ok());
static CHAPTER_DESCRIPTION: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".text-gray-500").ok());
static PAGE_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("picture img, .image-container img").ok());
static TITLE_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]+.?[0-9]+$").ok());

pub struct TCBScans {
    info: SourceInfo,
    net: Net,
}

impl TCBScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TCB Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("TCB Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        check_migration(&response)?;
        let response = response.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn popular_page(&self) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(format!("{BASE_URL}/projects")).await?;
        parse_projects(&document, &base)
    }
}

fn check_migration(response: &Response) -> Result<(), SourceError> {
    if response.code != 404 {
        return Ok(());
    }
    let Ok(url) = Url::parse(&response.url) else {
        return Ok(());
    };
    let first = url.path_segments().and_then(|mut segments| segments.next());
    if matches!(first, Some("mangas" | "chapters")) {
        return Err(SourceError::Io {
            host_unreachable: false,
        });
    }
    Ok(())
}

fn selector(
    selector: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<&'static Selector, SourceError> {
    selector
        .as_ref()
        .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = document.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn origin(base: &Url) -> String {
    let mut out = format!(
        "{}://{}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    );
    if let Some(port) = base.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    out
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    let origin = origin(base);
    if value.starts_with('/') {
        return format!("{origin}{value}");
    }
    let path = base.path();
    let directory = path.rfind('/').map_or("/", |index| &path[..=index]);
    format!("{origin}{directory}{value}")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            decoded.push((high << 4) | low);
            index += 3;
            continue;
        }
        decoded.push(byte);
        index += 1;
    }
    String::from_utf8(decoded).unwrap_or_else(|_| input.to_owned())
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn strip_domain(raw_url: &str) -> String {
    let candidate = raw_url.replace(' ', "%20");
    let candidate = if candidate.starts_with("//") {
        format!("https:{candidate}")
    } else {
        candidate
    };
    Url::parse(&candidate).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn parse_projects(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = selector(&CARD, "div.bg-card")?;
    let link_selector = selector(&CARD_LINK, "a[href].text-white")?;
    let image_selector = selector(&IMAGE, "img")?;
    let mut mangas = Vec::new();
    for card in document.select(card_selector) {
        let link = card
            .select(link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let title = jsoup_text(link);
        let url = strip_domain(&abs_url(base, link, "href"));
        let thumbnail_url = card
            .select(image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn chapter_name(title: &str, description: Option<&str>) -> String {
    let number = TITLE_NUMBER
        .as_ref()
        .and_then(|regex| regex.find(title))
        .map(|found| found.as_str());
    let mut name = match number {
        Some(number) => format!("Chapter {number}"),
        None => title.to_owned(),
    };
    if let Some(description) = description {
        name.push_str(": ");
        name.push_str(description);
    }
    name
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_selector = selector(&CHAPTER_LINK, "div.grid a")?;
    let title_selector = selector(&CHAPTER_TITLE, "div.font-bold:not(.flex)")?;
    let description_selector = selector(&CHAPTER_DESCRIPTION, ".text-gray-500")?;
    Ok(document
        .select(link_selector)
        .map(|element| {
            let title = elements_text(element.select(title_selector));
            let description = element
                .select(description_selector)
                .next()
                .map(jsoup_text)
                .filter(|text| !text.is_empty());
            SChapter {
                url: strip_domain(&abs_url(base, element, "href")),
                name: chapter_name(&title, description.as_deref()),
                ..SChapter::default()
            }
        })
        .collect())
}

#[async_trait]
impl Source for TCBScans {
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
        self.popular_page().await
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
        let page = self.popular_page().await?;
        let mangas = page
            .mangas
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_ref()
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
        let (document, base) = self.get_document(Self::manga_url(&manga)).await?;
        let detail_selector = selector(&DETAIL, "div.order-1")?;
        let image_selector = selector(&DETAIL_IMAGE, "img")?;
        let title_selector = selector(&DETAIL_TITLE, "h1")?;
        let description_selector = selector(&DETAIL_DESCRIPTION, "p")?;
        let detail = document
            .select(detail_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))?;
        let title = detail
            .select(title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let details = SManga {
            url: manga.url,
            title: Some(title),
            description: detail.select(description_selector).next().map(jsoup_text),
            thumbnail_url: detail
                .select(image_selector)
                .next()
                .map(|image| abs_url(&base, image, "src")),
            initialized: true,
            ..SManga::default()
        };
        let chapters = parse_chapters(&document, &base)?;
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
        let (document, base) = self.get_document(Self::chapter_url(chapter)).await?;
        let image_selector = selector(&PAGE_IMAGE, "picture img, .image-container img")?;
        Ok(document
            .select(image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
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
    use super::*;

    #[test]
    fn chapter_names_use_the_trailing_number_or_the_whole_title() {
        assert_eq!(chapter_name("Chapter 10", None), "Chapter 10");
        assert_eq!(
            chapter_name(
                "Ace Novel - Manga Adaptation Chapter 4",
                Some("Final Chapter: Ace's Adventure")
            ),
            "Ace Novel - Manga Adaptation Chapter 4: Final Chapter: Ace's Adventure"
        );
        assert_eq!(chapter_name("One Piece Chapter 1.5", None), "Chapter 1.5");
    }

    #[test]
    fn strips_the_domain_and_builds_urls() {
        assert_eq!(
            strip_domain("https://tcbonepiecechapters.com/mangas/1/ace"),
            "/mangas/1/ace"
        );
        let base = Url::parse("https://tcbonepiecechapters.com/projects").expect("url");
        assert_eq!(
            resolve_url(&base, "/mangas/1/ace"),
            "https://tcbonepiecechapters.com/mangas/1/ace"
        );
        assert_eq!(
            resolve_url(&base, "//cdn.example/file.png"),
            "https://cdn.example/file.png"
        );
    }
}
