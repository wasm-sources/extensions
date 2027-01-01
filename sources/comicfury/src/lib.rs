use std::sync::LazyLock;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Local, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;

#[cfg(target_arch = "wasm32")]
mod wasm;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comicfury.com";
const PREF_AUTHORS_NOTES: &str = "showAuthorsNotes";
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";
const ARCHIVE_CHAPTER_SELECTOR: &str = "div.archive-chapter";
const ARCHIVE_COMIC_SELECTOR: &str = "div.archive-comic";
const NEXT_PAGE_SELECTOR: &str = "span.vfpagecurrent + a.vfpage";

const SOURCE_IDS: &[(&str, i64)] = &[
    ("all", 5_182_817_189_941_556_265),
    ("de", 7_464_199_493_988_606_175),
    ("en", 6_251_704_791_239_468_278),
    ("es", 4_984_634_867_953_711_392),
    ("fi", 6_411_256_237_640_188_165),
    ("fr", 2_880_365_189_708_146_138),
    ("it", 4_412_608_991_854_703_246),
    ("ja", 8_819_952_928_004_218_630),
    ("other", 501_810_935_334_397_655),
    ("pl", 7_974_978_914_502_436_971),
    ("pt-BR", 8_655_141_799_625_656_041),
    ("ru", 2_995_199_135_797_572_970),
    ("zh", 6_187_036_261_988_654_925),
];

static DAY_MONTH_YEAR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\d{1,2}\s?\w{3,9}\s?\w{2,4}$").ok());
static MONTH_DAY_YEAR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\w{3,9}\s?\d{1,2}\s?\w{2,4}$").ok());
static DOT_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\d{1,2}\.\d{1,2}\.\d{4}$").ok());
static META_CHARSET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)charset\s*=\s*["']?([a-z0-9_-]+)"#).ok());

const MONTHS: &[&str] = &[
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

#[derive(Clone)]
struct SearchFilters {
    tags: String,
    sort: usize,
    last_updated: usize,
    completed: bool,
    violence: usize,
    nudity: usize,
    strong_language: usize,
    sexual: usize,
}

impl SearchFilters {
    fn new(sort: usize) -> Self {
        Self {
            tags: String::new(),
            sort,
            last_updated: 0,
            completed: false,
            violence: 2,
            nudity: 2,
            strong_language: 2,
            sexual: 2,
        }
    }

    fn apply(&mut self, changes: &[FilterChange]) {
        for change in changes {
            match change.position {
                0 => {
                    if let Some(value) = &change.text_state {
                        self.tags.clone_from(value);
                    }
                }
                2 => set_state(&mut self.sort, change.select_state),
                4 => set_state(&mut self.last_updated, change.select_state),
                5 => {
                    if let Some(value) = change.check_box_state {
                        self.completed = value;
                    }
                }
                8 => set_state(&mut self.violence, change.select_state),
                9 => set_state(&mut self.nudity, change.select_state),
                10 => set_state(&mut self.strong_language, change.select_state),
                11 => set_state(&mut self.sexual, change.select_state),
                _ => {}
            }
        }
    }
}

fn set_state(slot: &mut usize, state: Option<i32>) {
    if let Some(state) = state.and_then(|state| usize::try_from(state).ok()) {
        *slot = state;
    }
}

pub struct Comicfury {
    info: SourceInfo,
    net: Net,
    show_authors_notes: Mutex<bool>,
}

impl Comicfury {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "Comic Fury".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Comic Fury ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_authors_notes: Mutex::new(false),
        }
    }

    fn site_lang(&self) -> &str {
        if self.info.lang == "pt-BR" {
            "pt"
        } else {
            self.info.lang.as_str()
        }
    }

    fn authors_notes_enabled(&self) -> bool {
        self.show_authors_notes.lock().is_ok_and(|guard| *guard)
    }

    fn search_url(&self, page: i32, query: &str, filters: &SearchFilters) -> String {
        let tags = filters.tags.replace(", ", ",");
        format!(
            "{BASE_URL}/search.php?query={}&page={page}&language={}&tags={}&sort={}&lastupdate={}&completed={}&fv={}&fn={}&fl={}&fs={}",
            encode_component(query),
            encode_component(self.site_lang()),
            encode_encoded_component(&tags),
            filters.sort,
            filters.last_updated,
            i32::from(!filters.completed),
            filters.violence,
            filters.nudity,
            filters.strong_language,
            filters.sexual,
        )
    }

    async fn run_search(
        &self,
        page: i32,
        query: &str,
        filters: &SearchFilters,
    ) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(self.search_url(page, query, filters)))
            .await?
            .success()?;
        let doc = parse_document(&response);
        parse_search_results(&doc, &response.url)
    }

    async fn get_manga_details(&self, mut manga: SManga, url: &str) -> Result<SManga, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse_document(&response);
        manga.url = strip_domain(&response.url);

        let description_tags = select_first(&doc, "div.description-tags")?;
        manga.description = description_tags
            .and_then(|element| element.parent())
            .and_then(ElementRef::wrap)
            .map(own_text)
            .or_else(|| {
                select_first(&doc, "div.username-and-title em")
                    .ok()
                    .flatten()
                    .map(jsoup_text)
            });
        manga.genre = description_tags.map(|element| {
            element
                .children()
                .filter_map(ElementRef::wrap)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", ")
        });
        if manga.genre.is_none() {
            manga.genre = authorinfo_genres(&doc)?;
        }
        manga.author = Some(
            select_all(&doc, "a.authorname")?
                .iter()
                .map(|element| jsoup_text(*element))
                .collect::<Vec<_>>()
                .join(", "),
        );
        Ok(manga)
    }

    async fn get_chapter_list(&self, url: &str) -> Result<Vec<SChapter>, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let response_url = response.url.clone();
        let archive_links = {
            let doc = parse_document(&response);
            archive_links(&doc, &response_url)?
        };
        let mut chapters = Vec::new();

        if archive_links.is_empty() {
            chapters.extend(self.collect(response, None).await?);
        } else {
            for (chapter_url, header) in archive_links {
                let page = self.net.send(Request::get(chapter_url)).await?.success()?;
                chapters.extend(self.collect(page, Some(&header)).await?);
            }
        }

        if chapters.is_empty()
            && let Some(slug) = archive_slug(&response_url)
            && let Ok(custom) = self
                .net
                .send(Request::get(format!(
                    "https://{slug}.webcomic.ws/archive/comics"
                )))
                .await
            && let Ok(custom) = custom.success()
        {
            chapters = parse_custom_layout(&custom);
        }

        for (index, chapter) in chapters.iter_mut().enumerate() {
            chapter.chapter_number =
                u16::try_from(index).map_or_else(|_| f32::from(u16::MAX), f32::from);
        }
        chapters.reverse();
        Ok(chapters)
    }

    async fn collect(
        &self,
        first: Response,
        header: Option<&str>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut current = Some(first);
        while let Some(response) = current {
            let (found, next) = {
                let doc = parse_document(&response);
                (
                    archive_chapters(&doc, &response.url, header)?,
                    next_page_url(&doc, &response.url)?,
                )
            };
            chapters.extend(found);
            current = match next {
                Some(url) => Some(self.net.send(Request::get(url)).await?.success()?),
                None => None,
            };
        }
        Ok(chapters)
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

fn source_id(lang: &str) -> i64 {
    SOURCE_IDS
        .iter()
        .find(|(code, _)| *code == lang)
        .map_or(0, |(_, id)| *id)
}

fn filter_list(sort_index: usize) -> Vec<Filter> {
    vec![
        Filter::Text {
            name: "Tags".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Sort By".to_owned(),
            values: ["Relevance", "Popularity", "Last Update"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: i32::try_from(sort_index).unwrap_or(0),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Last Updated".to_owned(),
            values: [
                "All Time",
                "This Week",
                "This Month",
                "This Year",
                "Completed Only",
            ]
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
            default: 0,
        },
        Filter::CheckBox {
            name: "Comic Completed".to_owned(),
            default: false,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Flags".to_owned(),
        },
        Filter::Select {
            name: "Violence".to_owned(),
            values: ["None / Minimal", "Violent Content", "Gore / Graphic"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 2,
        },
        Filter::Select {
            name: "Frontal Nudity".to_owned(),
            values: ["None", "Occasional", "Frequent"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 2,
        },
        Filter::Select {
            name: "Strong Language".to_owned(),
            values: ["None", "Occasional", "Frequent"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 2,
        },
        Filter::Select {
            name: "Sexual Content".to_owned(),
            values: [
                "No Sexual Content",
                "Sexual Situations",
                "Strong Sexual Themes",
            ]
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
            default: 2,
        },
    ]
}

fn preference_list(enabled: bool) -> Vec<Preference> {
    vec![Preference::SwitchPreference {
        key: Some(PREF_AUTHORS_NOTES.to_owned()),
        title: Some("Show author's notes".to_owned()),
        summary: Some(
            "Enable to see the author's notes at the end of chapters (if they're there)."
                .to_owned(),
        ),
        visible: true,
        enabled: true,
        current_value: Some(enabled),
        default: false,
    }]
}

fn parse_search_results(doc: &Html, base: &str) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for result in select_all(doc, "div.webcomic-result")? {
        let link = select_first_in(result, "div.webcomic-result-avatar a")?
            .ok_or_else(|| missing("webcomic avatar link"))?;
        let title = select_first_in(result, "div.webcomic-result-title")?
            .and_then(|element| element.attr("title"))
            .ok_or_else(|| missing("webcomic title"))?;
        let thumbnail = select_first_in(result, "div.webcomic-result-avatar a img")?
            .map(|element| abs_url(base, element, "src"));
        mangas.push(SManga {
            url: link.attr("href").unwrap_or_default().to_owned(),
            title: Some(title.to_owned()),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: select_first(doc, "div.search-next-page")?.is_some(),
    })
}

fn archive_links(doc: &Html, base: &str) -> Result<Vec<(String, String)>, SourceError> {
    let marker = parse_selector(ARCHIVE_CHAPTER_SELECTOR)?;
    let links = parse_selector("a")?;
    Ok(doc
        .select(&links)
        .filter(|element| element.select(&marker).next().is_some())
        .map(|element| {
            let header = select_first_in(element, ".archive-chapter-title")
                .ok()
                .flatten()
                .map_or_default(jsoup_text);
            let header = if header.is_empty() {
                jsoup_text(element)
            } else {
                header
            };
            (abs_url(base, element, "href"), header)
        })
        .collect())
}

fn archive_chapters(
    doc: &Html,
    base: &str,
    header: Option<&str>,
) -> Result<Vec<SChapter>, SourceError> {
    let marker = parse_selector(ARCHIVE_COMIC_SELECTOR)?;
    let links = parse_selector("a")?;
    Ok(doc
        .select(&links)
        .filter(|element| element.select(&marker).next().is_some())
        .map(|element| archive_chapter(base, element, header))
        .collect())
}

fn next_page_url(doc: &Html, base: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(NEXT_PAGE_SELECTOR)?;
    Ok(doc
        .select(&selector)
        .next()
        .map(|element| abs_url(base, element, "href"))
        .filter(|url| !url.is_empty()))
}

fn archive_chapter(base: &str, element: ElementRef<'_>, header: Option<&str>) -> SChapter {
    let comic_name = select_first_in(element, ".archive-comic-title")
        .ok()
        .flatten()
        .map_or_default(jsoup_text);
    let name = match header {
        Some(header) if !header.is_empty() => format!("{header} - {comic_name}"),
        _ => comic_name,
    };
    let date = select_first_in(element, ".archive-comic-date")
        .ok()
        .flatten()
        .map_or_default(jsoup_text);
    SChapter {
        url: strip_domain(&abs_url(base, element, "href")),
        name,
        date_upload: parse_date(&date),
        ..SChapter::default()
    }
}

fn parse_custom_layout(response: &Response) -> Vec<SChapter> {
    let doc = parse_document(response);
    let selectors = (
        parse_selector("div.archivecomic, div.nl-archivecomic"),
        parse_selector(".comicposttime, .nl-archivecomicposttime"),
        parse_selector("h3"),
        parse_selector("a"),
    );
    let (Ok(entries), Ok(dates), Ok(headings), Ok(links)) = selectors else {
        return Vec::new();
    };
    let mut chapters = Vec::new();
    for element in doc.select(&entries) {
        let Some(link) = element.select(&links).next() else {
            continue;
        };
        let header = element
            .parent()
            .and_then(ElementRef::wrap)
            .and_then(|parent| parent.prev_sibling_element())
            .and_then(|sibling| sibling.select(&headings).next())
            .map(jsoup_text);
        let comic_name = jsoup_text(link);
        let name = match header {
            Some(header) if !header.is_empty() => format!("{header} - {comic_name}"),
            _ => comic_name,
        };
        let date = element.select(&dates).next().map_or_default(jsoup_text);
        chapters.push(SChapter {
            url: abs_url(&response.url, link, "href"),
            name,
            date_upload: parse_date(&date),
            ..SChapter::default()
        });
    }
    chapters
}

fn archive_slug(response_url: &str) -> Option<String> {
    let url = url::Url::parse(response_url).ok()?;
    let segments = url.path_segments()?.collect::<Vec<_>>();
    let index = segments.iter().position(|segment| *segment == "read")?;
    segments
        .get(index + 1)
        .filter(|segment| !segment.is_empty())
        .map(|segment| (*segment).to_owned())
}

fn authorinfo_genres(doc: &Html) -> Result<Option<String>, SourceError> {
    for element in select_all(doc, "div.authorinfo")? {
        if jsoup_text(element).contains("Genre") {
            return Ok(Some(
                select_all_in(element, "a")?
                    .iter()
                    .map(|link| jsoup_text(*link))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }
    }
    Ok(None)
}

fn page_url(chapter: &SChapter) -> String {
    if chapter.url.starts_with("http") {
        chapter.url.clone()
    } else {
        format!("{BASE_URL}{}", chapter.url)
    }
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/read/{}/archive", after_query(&manga.url))
}

fn after_query(url: &str) -> &str {
    url.split_once("?url=").map_or(url, |(_, rest)| rest)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn image_pages(doc: &Html, page_url: &str) -> Result<Vec<Page>, SourceError> {
    let comic = select_first(doc, "div.is--comic-page")?.ok_or_else(|| missing("comic page"))?;
    let mut pages = Vec::new();
    for image in select_all_in(comic, "div.is--image-segment div img")? {
        pages.push(Page {
            index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
            url: page_url.to_owned(),
            image_url: Some(image.attr("src").unwrap_or_default().to_owned()),
            music_key: None,
        });
    }
    Ok(pages)
}

fn author_note_pages(doc: &Html, page_url: &str) -> Result<Vec<Page>, SourceError> {
    let comic = select_first(doc, "div.is--comic-page")?.ok_or_else(|| missing("comic page"))?;
    let mut pages = Vec::new();
    for _ in select_all_in(comic, "div.is--author-notes div.is--comment-box")? {
        let author = select_first(doc, "a.is--comment-author")?
            .map_or_default(|element| format!("Author's Notes from {}", own_text(element)));
        let content = select_first(doc, "div.is--comment-content")?
            .map_or_default(|element| element.inner_html());
        pages.push(Page {
            index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
            url: page_url.to_owned(),
            image_url: Some(text_interceptor_url(&author, &content)),
            music_key: None,
        });
    }
    Ok(pages)
}

fn text_interceptor_url(title: &str, text: &str) -> String {
    format!(
        "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
        encode_uri(title),
        encode_uri(text)
    )
}

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

fn parse_document(response: &Response) -> Html {
    Html::parse_document(&decode_html(&response.body))
}

fn decode_html(body: &[u8]) -> String {
    let head = body.get(..4096).unwrap_or(body);
    if let Some(pattern) = &*META_CHARSET
        && let Some(captures) = pattern.captures(&String::from_utf8_lossy(head))
        && let Some(charset) = captures.get(1)
        && matches!(
            charset.as_str().to_ascii_lowercase().as_str(),
            "iso-8859-1" | "iso8859-1" | "latin1" | "latin-1"
        )
    {
        return body.iter().map(|byte| char::from(*byte)).collect();
    }
    String::from_utf8_lossy(body).into_owned()
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select_all<'a>(scope: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).collect())
}

fn select_first<'a>(scope: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).next())
}

fn select_all_in<'a>(scope: ElementRef<'a>, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).collect())
}

fn select_first_in<'a>(
    scope: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).next())
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &str, element: ElementRef<'_>, attr: &str) -> String {
    let Some(href) = element
        .attr(attr)
        .map(str::trim)
        .filter(|href| !href.is_empty())
    else {
        return String::new();
    };
    match url::Url::parse(base).and_then(|base| base.join(href)) {
        Ok(url) => url.to_string(),
        Err(_) => href.to_owned(),
    }
}

fn strip_domain(raw: &str) -> String {
    let Some((_, rest)) = raw.split_once("://") else {
        return raw.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

fn encode_component(value: &str) -> String {
    encode(value, false, false)
}

fn encode_encoded_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' ' | b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | 0x00..=0x1f | 0x7f..=0xff => {
                push_percent(&mut out, byte);
            }
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn encode_uri(value: &str) -> String {
    encode(value, false, true)
}

fn encode(value: &str, keep_percent: bool, uri_style: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => true,
            b'%' => keep_percent,
            b'!' | b'*' | b'\'' | b'(' | b')' => uri_style,
            _ => false,
        };
        if keep {
            out.push(char::from(byte));
        } else {
            push_percent(&mut out, byte);
        }
    }
    out
}

fn push_percent(out: &mut String, byte: u8) {
    use std::fmt::Write as _;
    let _formatted = write!(out, "%{byte:02X}");
}

fn strip_ordinals(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while let Some(&ch) = chars.get(index) {
        if ch == ',' {
            index += 1;
            continue;
        }
        let after_digit = index
            .checked_sub(1)
            .and_then(|i| chars.get(i))
            .is_some_and(char::is_ascii_digit);
        let suffix = chars
            .get(index..index + 2)
            .map(|pair| pair.iter().collect::<String>());
        if after_digit
            && let Some(suffix) = suffix.as_deref()
            && matches!(suffix, "st" | "nd" | "rd" | "th")
        {
            index += 2;
            continue;
        }
        out.push(ch);
        index += 1;
    }
    out
}

fn parse_date(text: &str) -> i64 {
    let cleaned = strip_ordinals(text).trim().to_owned();
    if cleaned.contains(':') {
        return local_millis(parse_parts(&cleaned));
    }
    if DAY_MONTH_YEAR
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(&cleaned))
        || MONTH_DAY_YEAR
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(&cleaned))
    {
        return local_millis(parse_parts(&cleaned));
    }
    if DOT_DATE
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(&cleaned))
    {
        return local_millis(parse_dot_date(&cleaned));
    }
    0
}

fn local_millis(parts: Option<DateParts>) -> i64 {
    parts
        .and_then(|parts| parts.to_local())
        .map_or(0, |date| date.timestamp_millis())
}

struct DateParts {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
}

impl DateParts {
    fn to_local(&self) -> Option<chrono::DateTime<Local>> {
        let date = chrono::NaiveDate::from_ymd_opt(self.year, self.month, self.day)?;
        let naive = date.and_hms_opt(self.hour, self.minute, 0)?;
        Local.from_local_datetime(&naive).earliest()
    }
}

fn parse_parts(text: &str) -> Option<DateParts> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let month_position = tokens
        .iter()
        .position(|token| month_number(token).is_some())?;
    let month = month_number(tokens.get(month_position)?)?;
    let (day_token, year_token) = match month_position {
        0 => (tokens.get(1)?, tokens.get(2)?),
        1 => (tokens.first()?, tokens.get(2)?),
        _ => return None,
    };
    let day = day_token.parse::<u32>().ok()?;
    let year = parse_year(year_token)?;
    let (hour, minute) = parse_clock(&tokens)?;
    if day == 0 {
        return None;
    }
    Some(DateParts {
        year,
        month,
        day,
        hour,
        minute,
    })
}

fn parse_clock(tokens: &[&str]) -> Option<(u32, u32)> {
    if tokens.len() < 5 {
        return Some((0, 0));
    }
    let meridiem = tokens.get(4)?.to_ascii_lowercase();
    let (hour, minute) = tokens.get(3)?.split_once(':')?;
    let mut hour = hour.parse::<u32>().ok()?;
    let minute = minute.parse::<u32>().ok()?;
    if hour == 0 || hour > 12 || minute > 59 {
        return None;
    }
    match meridiem.as_str() {
        "am" => {
            if hour == 12 {
                hour = 0;
            }
        }
        "pm" => {
            if hour != 12 {
                hour += 12;
            }
        }
        _ => return None,
    }
    Some((hour, minute))
}

fn parse_year(token: &str) -> Option<i32> {
    if token.len() != 4 || !token.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    token.parse::<i32>().ok()
}

fn parse_dot_date(text: &str) -> Option<DateParts> {
    let mut parts = text.split('.');
    let day = parts.next()?.parse::<u32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let year = parse_year(parts.next()?)?;
    Some(DateParts {
        year,
        month,
        day,
        hour: 0,
        minute: 0,
    })
}

fn month_number(token: &str) -> Option<u32> {
    let word = token.to_ascii_lowercase();
    MONTHS
        .iter()
        .position(|month| word == *month || (word.len() >= 3 && month.starts_with(&word)))
        .map(|index| u32::try_from(index + 1).unwrap_or(1))
}

#[async_trait]
impl Source for Comicfury {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(0))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(preference_list(self.authors_notes_enabled()))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_authors_notes.lock()
        {
            *guard = enabled;
        }
        Ok(preference_list(self.authors_notes_enabled()))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.run_search(page, "", &SearchFilters::new(1)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.run_search(page, "", &SearchFilters::new(2)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut filters = SearchFilters::new(0);
        filters.apply(changes);
        self.run_search(page, query, &filters).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let archive_url = format!("{BASE_URL}/read/{}/archive", after_query(&manga.url));
        let details_url = format!("{BASE_URL}{}", manga.url);

        if fetch_chapters {
            chapters = self.get_chapter_list(&archive_url).await?;
        }
        if fetch_details {
            manga = self.get_manga_details(manga, &details_url).await?;
        }
        manga.initialized = true;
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
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(page_url(chapter)))
            .await?
            .success()?;
        let doc = parse_document(&response);
        if select_first(&doc, "div.is--comic-page")?.is_none() {
            return Ok(select_all(&doc, "#comicimage")?
                .iter()
                .enumerate()
                .map(|(index, image)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: response.url.clone(),
                    image_url: Some(image.attr("src").unwrap_or_default().to_owned()),
                    music_key: None,
                })
                .collect());
        }
        let mut pages = image_pages(&doc, &response.url)?;
        if self.authors_notes_enabled() {
            let offset = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            for mut page in author_note_pages(&doc, &response.url)? {
                page.index = page.index.saturating_add(offset);
                pages.push(page);
            }
        }
        Ok(pages)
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
        if url.contains(TEXT_INTERCEPTOR_HOST) {
            return Err(SourceError::Unsupported);
        }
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

    fn expected(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        chrono::NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|date| date.and_hms_opt(hour, minute, 0))
            .and_then(|naive| Local.from_local_datetime(&naive).earliest())
            .map_or(0, |date| date.timestamp_millis())
    }

    #[test]
    fn chapter_dates_use_the_local_clock() {
        assert_eq!(
            parse_date("3rd Dec 2026, 9:01 PM"),
            expected(2026, 12, 3, 21, 1)
        );
        assert_eq!(
            parse_date("19th Nov 2026, 9:01 PM"),
            expected(2026, 11, 19, 21, 1)
        );
        assert_eq!(parse_date("4 August 2026"), expected(2026, 8, 4, 0, 0));
        assert_eq!(parse_date("August 4 2026"), expected(2026, 8, 4, 0, 0));
        assert_eq!(parse_date("4.8.2026"), expected(2026, 8, 4, 0, 0));
        assert_eq!(parse_date("31 February 2026"), 0);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn ordinals_and_commas_are_removed() {
        assert_eq!(
            strip_ordinals("3rd Dec 2026, 9:01 PM"),
            "3 Dec 2026 9:01 PM"
        );
        assert_eq!(strip_ordinals("August 2026"), "August 2026");
        assert_eq!(strip_ordinals("12th"), "12");
    }

    #[test]
    fn search_urls_keep_the_filter_order() {
        let source = Comicfury::new("pt-BR", Net::Tape("unused".into()), Arc::new(|| 0));
        let filters = SearchFilters::new(1);
        assert_eq!(
            source.search_url(1, "love", &filters),
            "https://comicfury.com/search.php?query=love&page=1&language=pt&tags=&sort=1&lastupdate=0&completed=1&fv=2&fn=2&fl=2&fs=2"
        );
    }

    #[test]
    fn query_values_are_encoded_like_okhttp() {
        assert_eq!(encode_component("3 Dec 2026"), "3%20Dec%202026");
        assert_eq!(encode_encoded_component("a,b"), "a,b");
        assert_eq!(encode_uri("Author's Notes"), "Author's%20Notes");
    }

    #[test]
    fn manga_and_chapter_urls_are_absolute() {
        let manga = SManga {
            url: "/comicprofile.php?url=goldenshrike".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            manga_url(&manga),
            "https://comicfury.com/read/goldenshrike/archive"
        );
        let chapter = SChapter {
            url: "/read/goldenshrike/comics/3166792".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter),
            "https://comicfury.com/read/goldenshrike/comics/3166792"
        );
    }
}
