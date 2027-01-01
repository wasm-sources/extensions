#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://exhentai.net.br";
const SOURCE_ID: i64 = 1_408_140_394_859_123_923;
const DEFAULT_FILTER_VALUE: &str = "Padrão";
const ALPHABET: [&str; 27] = [
    DEFAULT_FILTER_VALUE,
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
];

static LIST_ITEM: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("article.itemP").ok());
static SEARCH_ITEM: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".post article.itemP").ok());
static NEXT_PAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".content-pagination li.active + li:not(.next)").ok());
static TITLE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("h3").ok());
static IMAGE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());
static LINK: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("a").ok());
static DETAIL_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".ex-manga-titles h1").ok());
static DETAIL_DESCRIPTION: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".ex-manga-synopsis .gerens-content p").ok());
static DETAIL_COVER: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".ex-manga-cover-box img").ok());
static META_ITEM: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".ex-meta-item").ok());
static GENRE_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".ex-tags-section a.ex-badge-tag").ok());
static CHAPTER_ROW: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("a.ex-chapter-row").ok());
static CHAPTER_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".ex-ch-left").ok());
static CHAPTER_DATE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".ex-ch-date").ok());
static PAGE_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.manga_image > img").ok());

pub struct ExHentaiNetBR {
    info: SourceInfo,
    net: Net,
}

impl ExHentaiNetBR {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ExHentai.net.br".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ExHentai.net.br ({})", lang.to_uppercase()),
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
        let response = self.net.send(Request::get(url)).await?.success()?;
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
}

#[must_use]
pub fn search_url(query: &str, letter: Option<&str>, page: i32) -> String {
    match letter {
        Some(letter) if query.trim().is_empty() => {
            format!("{BASE_URL}/lista-de-mangas?letra={letter}")
        }
        _ => format!("{BASE_URL}/page/{page}?s={}", encode_query_component(query)),
    }
}

fn encode_query_component(value: &str) -> String {
    let mut out = String::new();
    for &byte in value.as_bytes() {
        match byte {
            b' ' => out.push_str("%20"),
            b'"' => out.push_str("%22"),
            b'\'' => out.push_str("%27"),
            b'<' => out.push_str("%3C"),
            b'>' => out.push_str("%3E"),
            b'#' => out.push_str("%23"),
            b'&' => out.push_str("%26"),
            b'=' => out.push_str("%3D"),
            0x00..=0x1F | 0x7F..=0xFF => {
                let _formatted = write!(out, "%{byte:02X}");
            }
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn selected_letter(filters: &[FilterChange]) -> Option<&'static str> {
    let state = filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())?;
    ALPHABET
        .get(state)
        .copied()
        .filter(|value| *value != DEFAULT_FILTER_VALUE)
}

fn parse_date(value: Option<&str>) -> i64 {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| NaiveDate::parse_from_str(text, "%d/%m/%Y").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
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

fn own_text(element: ElementRef<'_>) -> String {
    use scraper::Node;
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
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

fn img_attr(base: &Url, element: ElementRef<'_>) -> String {
    for attr in ["data-lazy-src", "data-src", "data-cfsrc"] {
        if element.attr(attr).is_some() {
            return abs_url(base, element, attr);
        }
    }
    abs_url(base, element, "src")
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

fn artist(document: &Html) -> Result<Option<String>, SourceError> {
    let item_selector = selector(&META_ITEM, ".ex-meta-item")?;
    let link_selector = selector(&LINK, "a")?;
    for item in document.select(item_selector) {
        let labelled = item.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "span" && jsoup_text(child).to_lowercase().contains("artista")
        });
        if labelled {
            return Ok(item.select(link_selector).next().map(jsoup_text));
        }
    }
    Ok(None)
}

fn apply_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
    let title_selector = selector(&DETAIL_TITLE, ".ex-manga-titles h1")?;
    let description_selector =
        selector(&DETAIL_DESCRIPTION, ".ex-manga-synopsis .gerens-content p")?;
    let cover_selector = selector(&DETAIL_COVER, ".ex-manga-cover-box img")?;
    let genre_selector = selector(&GENRE_LINK, ".ex-tags-section a.ex-badge-tag")?;

    let title = document
        .select(title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let artist = artist(document)?;
    manga.title = Some(title);
    manga.description = document.select(description_selector).next().map(jsoup_text);
    manga.thumbnail_url = document
        .select(cover_selector)
        .next()
        .map(|image| img_attr(base, image));
    manga.author.clone_from(&artist);
    manga.artist = artist;
    manga.genre = Some(
        document
            .select(genre_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.initialized = true;
    Ok(())
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = selector(&CHAPTER_ROW, "a.ex-chapter-row")?;
    let title_selector = selector(&CHAPTER_TITLE, ".ex-ch-left")?;
    let date_selector = selector(&CHAPTER_DATE, ".ex-ch-date")?;
    let mut chapters = Vec::new();
    for row in document.select(row_selector) {
        let name = row
            .select(title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date = row.select(date_selector).next().map(jsoup_text);
        chapters.push(SChapter {
            name,
            date_upload: parse_date(date.as_deref()),
            url: strip_domain(&abs_url(base, row, "href")),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_manga_list(
    document: &Html,
    base: &Url,
    item_selector: &Selector,
) -> Result<MangasPage, SourceError> {
    let title_selector = selector(&TITLE, "h3")?;
    let image_selector = selector(&IMAGE, "img")?;
    let link_selector = selector(&LINK, "a")?;
    let next_selector = selector(&NEXT_PAGE, ".content-pagination li.active + li:not(.next)")?;

    let mut mangas = Vec::new();
    for item in document.select(item_selector) {
        let title = item
            .select(title_selector)
            .next()
            .map(own_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = item
            .select(image_selector)
            .next()
            .map(|image| img_attr(base, image));
        let link = item
            .select(link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(next_selector).next().is_some(),
    })
}

#[async_trait]
impl Source for ExHentaiNetBR {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name:
                    "Busca por título possue prioridade.\nDeixe em branco para pesquisar por letra"
                        .to_owned(),
            },
            Filter::Select {
                name: "Alfabeto".to_owned(),
                values: ALPHABET.iter().map(|value| (*value).to_owned()).collect(),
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
        let (document, base) = self
            .get_document(format!("{BASE_URL}/lista-de-mangas/page/{page}"))
            .await?;
        let item_selector = selector(&LIST_ITEM, "article.itemP")?;
        parse_manga_list(&document, &base, item_selector)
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
        let letter = selected_letter(filters);
        let (document, base) = self.get_document(search_url(query, letter, page)).await?;
        let item_selector = if letter.is_some() {
            selector(&LIST_ITEM, "article.itemP")?
        } else {
            selector(&SEARCH_ITEM, ".post article.itemP")?
        };
        parse_manga_list(&document, &base, item_selector)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(Self::manga_url(&manga)).await?;
        apply_details(&mut manga, &document, &base)?;
        let chapters = parse_chapters(&document, &base)?;
        Ok(MangaUpdate {
            manga,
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
        let image_selector = selector(&PAGE_IMAGE, "div.manga_image > img")?;
        Ok(document
            .select(image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(img_attr(&base, image)),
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
    fn dates_are_the_start_of_the_local_day() {
        let expected = Local
            .with_ymd_and_hms(2026, 12, 6, 0, 0, 0)
            .earliest()
            .map(|date| date.timestamp_millis());
        assert_eq!(Some(parse_date(Some("06/12/2026"))), expected);
        assert_eq!(parse_date(Some("2026-12-06")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn search_urls_switch_to_the_alphabet_page_only_for_blank_queries() {
        assert_eq!(
            search_url("", Some("B"), 1),
            "https://exhentai.net.br/lista-de-mangas?letra=B"
        );
        assert_eq!(
            search_url("love", Some("B"), 2),
            "https://exhentai.net.br/page/2?s=love"
        );
        assert_eq!(
            search_url("a b&c", None, 1),
            "https://exhentai.net.br/page/1?s=a%20b%26c"
        );
    }

    #[test]
    fn only_a_changed_select_value_counts_as_a_letter() {
        let change = |state| FilterChange {
            position: 1,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(selected_letter(&[change(0)]), None);
        assert_eq!(selected_letter(&[change(2)]), Some("B"));
        assert_eq!(selected_letter(&[]), None);
    }

    #[test]
    fn strips_the_domain_and_decodes_the_path() {
        assert_eq!(
            strip_domain("https://exhentai.net.br/manga/a-b/?x=1#frag"),
            "/manga/a-b/?x=1#frag"
        );
        assert_eq!(
            strip_domain("//exhentai.net.br/lista-de-mangas?letra=A"),
            "/lista-de-mangas?letra=A"
        );
    }

    #[test]
    fn lazy_attributes_win_over_src() {
        let document = Html::parse_document(
            "<div class='manga_image'><img data-src='/lazy.jpg' src='/src.jpg'></div>",
        );
        let base = Url::parse("https://exhentai.net.br/chapter/").expect("url");
        let image = document
            .select(&Selector::parse("img").expect("selector"))
            .next()
            .expect("image");
        assert_eq!(img_attr(&base, image), "https://exhentai.net.br/lazy.jpg");
    }
}
