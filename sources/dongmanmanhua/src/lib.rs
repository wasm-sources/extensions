#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Datelike, Local, NaiveDate, TimeZone, Weekday};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.dongmanmanhua.cn";
const SOURCE_ID: i64 = 4_222_375_517_460_530_289;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static POPULAR_ITEM: LazyLock<Option<Selector>> = LazyLock::new(|| {
    Selector::parse("div#dailyList .daily_section li a, div.daily_lst.comp li a").ok()
});
static SEARCH_ITEM: LazyLock<Option<Selector>> = LazyLock::new(|| {
    Selector::parse("#content > div.card_wrap.search ul:not(#filterLayer) li a").ok()
});
static SEARCH_NEXT: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.more_area, div.paginate a[onclick] + a").ok());
static SUBJECT: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("p.subj").ok());
static IMAGE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());
static TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("h1.subj, h3.subj").ok());
static DETAIL_HEADER: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".detail_header .info").ok());
static ASIDE_DETAIL: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#_asideDetail").ok());
static FIRST_AUTHOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".author:nth-of-type(1)").ok());
static SECOND_AUTHOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".author:nth-of-type(2)").ok());
static AUTHOR_AREA: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".author_area").ok());
static GENRE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse(".genre").ok());
static SUMMARY: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("p.summary").ok());
static DAY_INFO: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("p.day_info").ok());
static DETAIL_BODY: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#content > div.cont_box > div.detail_body").ok());
static DISCOVER_THUMB: LazyLock<Option<Selector>> = LazyLock::new(|| {
    Selector::parse("#content > div.cont_box > div.detail_header > span.thmb").ok()
});
static DISCOVER_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("img:not([alt='Representative image'])").ok());
static CHAPTER_ITEM: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("ul#_listUl li").ok());
static CHAPTER_NEXT: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.paginate a[onclick] + a").ok());
static CHAPTER_SUBJECT: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("span.subj span").ok());
static LINK: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("a").ok());
static CHAPTER_DATE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("span.date").ok());
static CHAPTER_BGM: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("em.ico_bgm").ok());
static AUDIO_SCRIPT: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div#naverAudioPlayer script").ok());
static BGM_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\bsource\s*:\s*["']([^"']+)["']"#).ok());
static PAGE_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div#_imageList > img").ok());

pub struct DongmanManhua {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl DongmanManhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Dongman Manhua".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Dongman Manhua ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(normalize_url(&url)))
            .await?
            .success()?;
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

fn selector(
    selector: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<&'static Selector, SourceError> {
    selector
        .as_ref()
        .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))
}

fn normalize_text(raw: &str) -> String {
    let visible: String = raw
        .chars()
        .filter(|character| !matches!(character, '\u{200b}' | '\u{200c}' | '\u{feff}'))
        .collect();
    visible.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(child) if child.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    normalize_text(&raw)
}

fn own_text(element: ElementRef<'_>) -> String {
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
    normalize_text(&raw)
}

fn normalize_url(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(|_| raw_url.to_owned(), Into::into)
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

fn search_url(query: &str, page: i32) -> String {
    let mut url = format!(
        "{BASE_URL}/search?keyword={}",
        encode_query_component(query)
    );
    if page > 1 {
        let _formatted = write!(url, "&page={page}");
    }
    url
}

fn parse_date(value: Option<&str>) -> i64 {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| {
            chrono::FixedOffset::east_opt(8 * 3600)?
                .from_local_datetime(&naive)
                .single()
        })
        .map_or(0, |date| date.timestamp_millis())
}

const fn weekday_selector(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "div._list_MONDAY",
        Weekday::Tue => "div._list_TUESDAY",
        Weekday::Wed => "div._list_WEDNESDAY",
        Weekday::Thu => "div._list_THURSDAY",
        Weekday::Fri => "div._list_FRIDAY",
        Weekday::Sat => "div._list_SATURDAY",
        Weekday::Sun => "div._list_SUNDAY",
    }
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let subject_selector = selector(&SUBJECT, "p.subj")?;
    let image_selector = selector(&IMAGE, "img")?;
    let title = element
        .select(subject_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    Ok(SManga {
        url: strip_domain(element.attr("href").unwrap_or_default()),
        title: Some(title),
        thumbnail_url: element
            .select(image_selector)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn distinct_by_url(mangas: Vec<SManga>) -> Vec<SManga> {
    let mut seen = std::collections::HashSet::new();
    mangas
        .into_iter()
        .filter(|manga| seen.insert(manga.url.clone()))
        .collect()
}

fn parse_chapter_page(
    document: &Html,
    base: &Url,
) -> Result<(Vec<SChapter>, Option<String>), SourceError> {
    let item_selector = selector(&CHAPTER_ITEM, "ul#_listUl li")?;
    let next_selector = selector(&CHAPTER_NEXT, "div.paginate a[onclick] + a")?;
    let chapters = document
        .select(item_selector)
        .map(|element| chapter_from_element(element, base))
        .collect::<Result<Vec<_>, _>>()?;
    let next = document
        .select(next_selector)
        .next()
        .map(|next| abs_url(base, next, "href"));
    Ok((chapters, next))
}

fn chapter_from_element(element: ElementRef<'_>, base: &Url) -> Result<SChapter, SourceError> {
    let subject_selector = selector(&CHAPTER_SUBJECT, "span.subj span")?;
    let link_selector = selector(&LINK, "a")?;
    let date_selector = selector(&CHAPTER_DATE, "span.date")?;
    let name = element
        .select(subject_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
    let link = element
        .select(link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
    let date = element.select(date_selector).next().map(jsoup_text);
    let bgm_selector = selector(&CHAPTER_BGM, "em.ico_bgm")?;
    let has_music = element.select(bgm_selector).next().is_some();
    Ok(SChapter {
        name,
        url: strip_domain(&abs_url(base, link, "href")),
        date_upload: parse_date(date.as_deref()),
        has_music,
        ..SChapter::default()
    })
}

fn substring_after<'a>(value: &'a str, separator: &str) -> &'a str {
    value
        .find(separator)
        .map_or(value, |index| &value[index + separator.len()..])
}

fn substring_before_last(value: &str, separator: char) -> &str {
    value
        .rfind(separator)
        .map_or(value, |index| &value[..index])
}

fn remove_surrounding(value: &str, delimiter: &str) -> String {
    if value.len() > delimiter.len() * 2
        && value.starts_with(delimiter)
        && value.ends_with(delimiter)
    {
        value[delimiter.len()..value.len() - delimiter.len()].to_owned()
    } else {
        value.to_owned()
    }
}

fn style_thumbnail(style: &str) -> Option<String> {
    let after = substring_after(style, "url(");
    let before = substring_before_last(after, ')');
    let unquoted = remove_surrounding(&remove_surrounding(before, "\""), "'");
    (!unquoted.trim().is_empty()).then_some(unquoted)
}

fn status(aside: Option<ElementRef<'_>>) -> Result<i32, SourceError> {
    let day_selector = selector(&DAY_INFO, "p.day_info")?;
    let text = aside
        .and_then(|aside| aside.select(day_selector).next())
        .map_or_default(jsoup_text);
    Ok(if text.contains("更新") {
        STATUS_ONGOING
    } else if text.contains("完结") {
        STATUS_COMPLETED
    } else {
        0
    })
}

fn extract_bgm_url(document: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let script_sel = selector(&AUDIO_SCRIPT, "div#naverAudioPlayer script")?;
    let Some(regex) = BGM_REGEX.as_ref() else {
        return Ok(None);
    };
    for script in document.select(script_sel) {
        let data: String = script.text().collect();
        if !data.contains("prismplayer") {
            continue;
        }
        if let Some(raw) = regex
            .captures(&data)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
        {
            return Ok(base.join(raw).ok().map(String::from));
        }
    }
    Ok(None)
}

fn parse_dongman_list_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    let base = Url::parse(BASE_URL).ok()?;
    if parsed.host_str() != base.host_str() {
        return None;
    }
    if parsed.path_segments()?.next_back() != Some("list") {
        return None;
    }
    let title_no = parsed
        .query_pairs()
        .find(|(k, _)| k == "title_no")
        .map(|(_, v)| v.into_owned())?;
    let mut out = base.join(parsed.path()).ok()?;
    out.query_pairs_mut()
        .clear()
        .append_pair("title_no", &title_no);
    Some(out.to_string())
}

fn manga_details(document: &Html) -> Result<SManga, SourceError> {
    let title_selector = selector(&TITLE, "h1.subj, h3.subj")?;
    let header_selector = selector(&DETAIL_HEADER, ".detail_header .info")?;
    let aside_selector = selector(&ASIDE_DETAIL, "#_asideDetail")?;
    let first_author_selector = selector(&FIRST_AUTHOR, ".author:nth-of-type(1)")?;
    let second_author_selector = selector(&SECOND_AUTHOR, ".author:nth-of-type(2)")?;
    let author_area_selector = selector(&AUTHOR_AREA, ".author_area")?;
    let genre_selector = selector(&GENRE, ".genre")?;
    let summary_selector = selector(&SUMMARY, "p.summary")?;
    let body_selector = selector(&DETAIL_BODY, "#content > div.cont_box > div.detail_body")?;
    let discover_thumb_selector = selector(
        &DISCOVER_THUMB,
        "#content > div.cont_box > div.detail_header > span.thmb",
    )?;
    let discover_selector = selector(&DISCOVER_IMAGE, "img:not([alt='Representative image'])")?;

    let title = document
        .select(title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let header = document.select(header_selector).next();
    let aside = document.select(aside_selector).next();
    let author = header
        .and_then(|header| header.select(first_author_selector).next())
        .map(own_text)
        .or_else(|| {
            header
                .and_then(|header| header.select(author_area_selector).next())
                .map(own_text)
        });
    let artist = header
        .and_then(|header| header.select(second_author_selector).next())
        .map(own_text)
        .or_else(|| {
            header
                .and_then(|header| header.select(author_area_selector).next())
                .map(own_text)
        })
        .or_else(|| author.clone());
    let genres: Vec<String> = header.map_or_default(|header| {
        header
            .select(genre_selector)
            .flat_map(|el| {
                jsoup_text(el)
                    .split(' ')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect()
    });
    let description = aside
        .and_then(|aside| aside.select(summary_selector).next())
        .and_then(|el| {
            let mut md = ext_common::markdown::MarkdownDescription::default();
            md.description_html(&el.inner_html(), BASE_URL, false);
            md.build()
        });
    let thumbnail_url = document
        .select(body_selector)
        .next()
        .and_then(|body| body.attr("style"))
        .and_then(style_thumbnail)
        .or_else(|| {
            document
                .select(discover_thumb_selector)
                .next()
                .and_then(|thumb| {
                    thumb
                        .select(discover_selector)
                        .find_map(|image| image.attr("src"))
                })
                .map(str::to_owned)
        });
    Ok(SManga {
        title: Some(title),
        author,
        artist,
        genres,
        description,
        status: status(aside)?,
        thumbnail_url,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for DongmanManhua {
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
        let (document, base) = self
            .get_document(format!("{BASE_URL}/dailySchedule"))
            .await?;
        let item_selector = selector(&POPULAR_ITEM, "div#dailyList .daily_section li a")?;
        let mangas = document
            .select(item_selector)
            .map(|element| manga_from_element(element, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas: distinct_by_url(mangas),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_document(format!(
                "{BASE_URL}/dailySchedule?sortOrder=UPDATE&webtoonCompleteType=ONGOING"
            ))
            .await?;
        let day = Local
            .timestamp_millis_opt((self.now)())
            .single()
            .map_or(Weekday::Mon, |date| date.weekday());
        let item_selector =
            Selector::parse(&format!("div#dailyList > {} li > a", weekday_selector(day)))
                .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
        let mangas = document
            .select(&item_selector)
            .map(|element| manga_from_element(element, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas: distinct_by_url(mangas),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(search_url(query, page)).await?;
        let item_selector = selector(
            &SEARCH_ITEM,
            "#content > div.card_wrap.search ul:not(#filterLayer) li a",
        )?;
        let next_selector = selector(&SEARCH_NEXT, "div.more_area, div.paginate a[onclick] + a")?;
        let mangas = document
            .select(item_selector)
            .map(|element| manga_from_element(element, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(next_selector).next().is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, mut chapter_list, mut next) = {
            let (document, base) = self.get_document(Self::manga_url(&manga)).await?;
            let mut details = manga_details(&document)?;
            details.url = manga.url;
            details.initialized = true;
            let (page_chapters, page_next) = if fetch_chapters {
                parse_chapter_page(&document, &base)?
            } else {
                (Vec::new(), None)
            };
            (details, page_chapters, page_next)
        };
        if !fetch_chapters {
            chapter_list = chapters;
            next = None;
        }
        while let Some(url) = next {
            next = {
                let (document, base) = self.get_document(url).await?;
                let (page_chapters, page_next) = parse_chapter_page(&document, &base)?;
                chapter_list.extend(page_chapters);
                page_next
            };
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let image_selector = selector(&PAGE_IMAGE, "div#_imageList > img")?;
        let music = extract_bgm_url(&document, &base)?;
        Ok(document
            .select(image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.attr("data-url").unwrap_or_default().to_owned()),
                music_key: music.clone(),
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

    async fn fetch_music(&self, page: &Page) -> Result<Fetched, SourceError> {
        let url = page
            .music_key
            .as_deref()
            .filter(|u| !u.is_empty())
            .ok_or(SourceError::NotFound)?;
        self.fetch_to_file(url).await
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(parse_dongman_list_url(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let list_url = parse_dongman_list_url(url).ok_or(SourceError::NotFound)?;
        let (document, _) = self.get_document(list_url.clone()).await?;
        let mut manga = manga_details(&document)?;
        manga.url = strip_domain(&list_url);
        manga.initialized = true;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_the_start_of_the_local_day() {
        let expected = chrono::FixedOffset::east_opt(8 * 3600)
            .and_then(|tz| tz.with_ymd_and_hms(2025, 11, 16, 0, 0, 0).single())
            .map(|date| date.timestamp_millis());
        assert_eq!(Some(parse_date(Some(" 2025-11-16 "))), expected);
        assert_eq!(parse_date(Some("16/11/2025")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn strips_protocol_relative_hrefs_and_decodes_chinese_paths() {
        assert_eq!(
            strip_domain("//www.dongmanmanhua.cn/LOVE/womengonghuideaidou/list?title_no=2793"),
            "/LOVE/womengonghuideaidou/list?title_no=2793"
        );
        assert_eq!(
            strip_domain(
                "https://www.dongmanmanhua.cn/LOVE/x/%E5%85%8D%E8%B4%B9%E7%AC%AC1%E5%AD%A3-%E5%90%8E%E8%AE%B0/viewer?title_no=1&episode_no=2"
            ),
            "/LOVE/x/免费第1季-后记/viewer?title_no=1&episode_no=2"
        );
        assert_eq!(
            strip_domain("/episodeList?titleNo=1179"),
            "/episodeList?titleNo=1179"
        );
    }

    #[test]
    fn normalizes_requests_with_percent_encoded_chinese() {
        assert_eq!(
            normalize_url(
                "https://www.dongmanmanhua.cn/LOVE/womengonghuideaidou/免费第1季-后记/viewer?title_no=2793&episode_no=43"
            ),
            "https://www.dongmanmanhua.cn/LOVE/womengonghuideaidou/%E5%85%8D%E8%B4%B9%E7%AC%AC1%E5%AD%A3-%E5%90%8E%E8%AE%B0/viewer?title_no=2793&episode_no=43"
        );
        assert_eq!(
            normalize_url(
                "https://www.dongmanmanhua.cn/dailySchedule?sortOrder=UPDATE&webtoonCompleteType=ONGOING"
            ),
            "https://www.dongmanmanhua.cn/dailySchedule?sortOrder=UPDATE&webtoonCompleteType=ONGOING"
        );
    }

    #[test]
    fn builds_search_urls() {
        assert_eq!(
            search_url("love", 1),
            "https://www.dongmanmanhua.cn/search?keyword=love"
        );
        assert_eq!(
            search_url("a b", 2),
            "https://www.dongmanmanhua.cn/search?keyword=a%20b&page=2"
        );
    }

    #[test]
    fn picks_the_weekday_section() {
        assert_eq!(weekday_selector(Weekday::Sun), "div._list_SUNDAY");
        assert_eq!(weekday_selector(Weekday::Thu), "div._list_THURSDAY");
    }

    #[test]
    fn reads_thumbnails_from_inline_styles() {
        let style = "background:#fff url(https://cdn.example/a.jpg?x-w_306) no-repeat 100% 100%;background-size:306px";
        assert_eq!(
            style_thumbnail(style).as_deref(),
            Some("https://cdn.example/a.jpg?x-w_306")
        );
        assert_eq!(
            style_thumbnail("background:#fff").as_deref(),
            Some("background:#fff")
        );
        assert_eq!(style_thumbnail("  "), None);
        assert_eq!(
            style_thumbnail("background:url(\"https://cdn.example/a.jpg\")"),
            Some("https://cdn.example/a.jpg".to_owned())
        );
    }
}
