#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ego_tree::NodeRef;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangakatana.com";
const SOURCE_ID: i64 = 3_170_561_626_848_540_385;
const SERVER_PREF: &str = "server_preference";
const HOST_OFFSET_SECS: i32 = 7 * 3600;
const EMPTY_PAGE_RETRIES: u32 = 3;
const EMPTY_PAGE_DELAY_SECS: u64 = 3;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_UNKNOWN: i32 = 0;

const TYPE_VALUES: &[&str] = &["book_name", "author"];
const INCLUSION_MODE_VALUES: &[&str] = &["and", "or"];
const SORT_VALUES: &[&str] = &["latest", "new", "az", "numc"];
const STATUS_VALUES: &[&str] = &["", "0", "1", "2"];

const GENRES: &[(&str, &str)] = &[
    ("4-koma", "4 koma"),
    ("action", "Action"),
    ("adult", "Adult"),
    ("adventure", "Adventure"),
    ("artbook", "Artbook"),
    ("award-winning", "Award winning"),
    ("comedy", "Comedy"),
    ("cooking", "Cooking"),
    ("doujinshi", "Doujinshi"),
    ("drama", "Drama"),
    ("ecchi", "Ecchi"),
    ("erotica", "Erotica"),
    ("fantasy", "Fantasy"),
    ("gender-bender", "Gender Bender"),
    ("gore", "Gore"),
    ("harem", "Harem"),
    ("historical", "Historical"),
    ("horror", "Horror"),
    ("isekai", "Isekai"),
    ("josei", "Josei"),
    ("loli", "Loli"),
    ("manhua", "Manhua"),
    ("manhwa", "Manhwa"),
    ("martial-arts", "Martial Arts"),
    ("mecha", "Mecha"),
    ("medical", "Medical"),
    ("music", "Music"),
    ("mystery", "Mystery"),
    ("one-shot", "One shot"),
    ("overpowered-mc", "Overpowered MC"),
    ("psychological", "Psychological"),
    ("reincarnation", "Reincarnation"),
    ("romance", "Romance"),
    ("school-life", "School Life"),
    ("sci-fi", "Sci-fi"),
    ("seinen", "Seinen"),
    ("sexual-violence", "Sexual violence"),
    ("shota", "Shota"),
    ("shoujo", "Shoujo"),
    ("shoujo-ai", "Shoujo Ai"),
    ("shounen", "Shounen"),
    ("shounen-ai", "Shounen Ai"),
    ("slice-of-life", "Slice of Life"),
    ("sports", "Sports"),
    ("super-power", "Super power"),
    ("supernatural", "Supernatural"),
    ("survival", "Survival"),
    ("time-travel", "Time Travel"),
    ("tragedy", "Tragedy"),
    ("webtoon", "Webtoon"),
    ("yaoi", "Yaoi"),
    ("yuri", "Yuri"),
];

const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

static IMAGE_ARRAY_NAME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("data-src['\"],\\s*([0-9A-Za-z_]+)").ok());
static IMAGE_URL_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"'([^']*)'").ok());
static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z]{3})-([0-9]{2})-([0-9]{4})$").ok());

pub struct Mangakatana {
    info: SourceInfo,
    net: Net,
    server: Mutex<String>,
}

impl Mangakatana {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaKatana".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaKatana ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            server: Mutex::new(String::new()),
        }
    }

    async fn get_doc(&self, url: &str, accept_not_found: bool) -> Result<(Html, Url), SourceError> {
        let mut retries: u32 = 0;
        loop {
            if let Some(page) = self.fetch_page(url, accept_not_found).await? {
                return Ok(page);
            }
            if retries == EMPTY_PAGE_RETRIES {
                return Err(SourceError::Other(
                    "The site sent an empty page, try again later".to_owned(),
                ));
            }
            retries += 1;
            sleep_secs(EMPTY_PAGE_DELAY_SECS).await;
        }
    }

    async fn fetch_page(
        &self,
        url: &str,
        accept_not_found: bool,
    ) -> Result<Option<(Html, Url)>, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let response = if accept_not_found && response.code == 404 {
            response
        } else {
            response.success()?
        };
        let doc = Html::parse_document(&response.text());
        if !has_body_children(&doc)? {
            return Ok(None);
        }
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok(Some((doc, base)))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn server_suffix(&self) -> String {
        let value = self
            .server
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.clone());
        if value.trim().is_empty() {
            String::new()
        } else {
            format!("?sv={value}")
        }
    }

    fn current_server(&self) -> String {
        self.server
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.clone())
    }

    fn build_preferences(current: String) -> Vec<Preference> {
        vec![Preference::ListPreference {
            key: Some(SERVER_PREF.to_owned()),
            title: Some("Server preference".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(String::new()),
            entries: vec![
                "Server 1".to_owned(),
                "Server 2".to_owned(),
                "Server 3".to_owned(),
            ],
            entry_values: vec![String::new(), "mk".to_owned(), "3".to_owned()],
        }]
    }

    fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
        let url = if query.is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/manga/page/{page}"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("filter", "1");
            append_filter_params(&mut url, changes);
            url
        } else {
            let type_index = select_state(changes, 1, 0);
            let type_value = TYPE_VALUES.get(type_index).copied().unwrap_or_default();
            let mut url = Url::parse(&format!("{BASE_URL}/page/{page}"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair("search", query)
                .append_pair("search_by", type_value);
            url
        };
        Ok(url.to_string())
    }
}

fn append_filter_params(url: &mut Url, changes: &[FilterChange]) {
    let genres = tri_states(changes, 3);
    let included: Vec<&str> = GENRES
        .iter()
        .zip(&genres)
        .filter_map(|((value, _), state)| (*state == TriState::Include).then_some(*value))
        .collect();
    let excluded: Vec<&str> = GENRES
        .iter()
        .zip(&genres)
        .filter_map(|((value, _), state)| (*state == TriState::Exclude).then_some(*value))
        .collect();
    let inclusion = INCLUSION_MODE_VALUES
        .get(select_state(changes, 4, 0))
        .copied()
        .unwrap_or_default();
    let order = SORT_VALUES
        .get(select_state(changes, 5, 0))
        .copied()
        .unwrap_or_default();
    let status = STATUS_VALUES
        .get(select_state(changes, 6, 0))
        .copied()
        .unwrap_or_default();
    let chapters = text_state(changes, 9);

    let mut pairs: Vec<(&str, String)> = Vec::new();
    if !included.is_empty() {
        pairs.push(("include", included.join("_")));
    }
    if !excluded.is_empty() {
        pairs.push(("exclude", excluded.join("_")));
    }
    pairs.push(("include_mode", inclusion.to_owned()));
    pairs.push(("order", order.to_owned()));
    if !status.is_empty() {
        pairs.push(("status", status.to_owned()));
    }
    let trimmed = chapters.trim();
    let chapters_value = match trimmed {
        "-1" => "e1".to_owned(),
        "" => "1".to_owned(),
        other => other.to_owned(),
    };
    pairs.push(("chapters", chapters_value));

    let mut query = url.query_pairs_mut();
    for (key, value) in pairs {
        query.append_pair(key, &value);
    }
}

fn select_state(changes: &[FilterChange], position: i32, default: usize) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(default)
}

fn tri_states(changes: &[FilterChange], position: i32) -> Vec<TriState> {
    let mut states = vec![TriState::Ignore; GENRES.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(state) = inner.tri_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = state;
        }
    }
    states
}

fn text_state(changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn filter_list() -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "NOTE: Other filters ignored if using text search!".to_owned(),
        },
        Filter::Select {
            name: "Text search by".to_owned(),
            values: vec!["Title".to_owned(), "Author".to_owned()],
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(_, name)| Filter::TriState {
                    name: (*name).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
        Filter::Select {
            name: "Genre inclusion mode".to_owned(),
            values: vec!["And".to_owned(), "Or".to_owned()],
            default: 0,
        },
        Filter::Select {
            name: "Sort by".to_owned(),
            values: vec![
                "Latest update".to_owned(),
                "New manga".to_owned(),
                "A-Z".to_owned(),
                "Number of chapters".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: vec![
                "All".to_owned(),
                "Cancelled".to_owned(),
                "Ongoing".to_owned(),
                "Completed".to_owned(),
            ],
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Input -1 to search for only oneshots".to_owned(),
        },
        Filter::Text {
            name: "Minimum Chapters".to_owned(),
            default: String::new(),
        },
    ];
    filters.shrink_to_fit();
    filters
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in element.children() {
        append_text(&mut out, child);
    }
    normalize_ws(&out)
}

fn append_text(out: &mut String, node: NodeRef<'_, Node>) {
    if let Node::Text(text) = node.value() {
        out.push_str(&text.text);
        return;
    }
    let Some(element) = ElementRef::wrap(node) else {
        return;
    };
    let block = BLOCK_ELEMENTS.contains(&element.value().name());
    if block {
        out.push(' ');
    }
    for child in element.children() {
        append_text(out, child);
    }
    if block {
        out.push(' ');
    }
}

fn normalize_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector("div#book_list > div.item")?;
    let link_sel = selector("div.text > h3 > a")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let link = element
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing title link".to_owned()))?;
        mangas.push(SManga {
            url: strip_origin(&abs_url(base, link, "href")),
            title: Some(own_text(link)),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&selector("a.next.page-numbers")?)
            .next()
            .is_some(),
    })
}

fn strip_origin(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(inner) if inner.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize_ws(&raw)
}

fn parse_thumbnail(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let image_sel = selector("div.media div.cover img")?;
    Ok(doc
        .select(&image_sel)
        .next()
        .map(|img| abs_url(base, img, "src")))
}

fn parse_status(raw: Option<&str>) -> i32 {
    match raw {
        Some(status) if status.contains("Ongoing") => STATUS_ONGOING,
        Some(status) if status.contains("Completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let title_sel = selector("h1.heading")?;
    let author_sel = selector(".author")?;
    let summary_sel = selector(".summary > p")?;
    let alt_sel = selector(".alt_name")?;
    let status_sel = selector(".value.status")?;
    let genre_sel = selector(".genres > a")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let author = doc
        .select(&author_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let mut md = MarkdownDescription::default();
    if let Some(summary) = doc.select(&summary_sel).next() {
        md.description_html(&summary.inner_html(), base.as_str(), false);
    }
    let alt_names: Vec<String> = doc
        .select(&alt_sel)
        .next()
        .map_or_else(String::new, jsoup_text)
        .split(" ; ")
        .map(str::to_owned)
        .collect();
    md.alt_titles(&alt_names, "Alternative Names");
    let status = parse_status(doc.select(&status_sel).next().map(jsoup_text).as_deref());
    let genre = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        author: (!author.is_empty()).then_some(author),
        description: md.build(),
        genres: genre
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        alt_titles: alt_names,
        genre: Some(genre),
        status,
        thumbnail_url: parse_thumbnail(doc, base)?,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = selector("tr")?;
    let chapter_sel = selector(".chapter")?;
    let link_sel = selector("a")?;
    let time_sel = selector(".update_time")?;
    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        if row.select(&chapter_sel).next().is_none() {
            continue;
        }
        let link = row
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        chapters.push(SChapter {
            url: strip_origin(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            date_upload: parse_date(row.select(&time_sel).next().map(jsoup_text).as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Some(re) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = re.captures(raw.trim()) else {
        return 0;
    };
    let month = match captures.get(1).map(|m| m.as_str().to_ascii_lowercase()) {
        Some(name) if name == "jan" => 1,
        Some(name) if name == "feb" => 2,
        Some(name) if name == "mar" => 3,
        Some(name) if name == "apr" => 4,
        Some(name) if name == "may" => 5,
        Some(name) if name == "jun" => 6,
        Some(name) if name == "jul" => 7,
        Some(name) if name == "aug" => 8,
        Some(name) if name == "sep" => 9,
        Some(name) if name == "oct" => 10,
        Some(name) if name == "nov" => 11,
        Some(name) if name == "dec" => 12,
        _ => return 0,
    };
    let day = captures
        .get(2)
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .unwrap_or(0);
    let year = captures
        .get(3)
        .and_then(|m| m.as_str().parse::<i32>().ok())
        .unwrap_or(0);
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |instant| instant.timestamp_millis())
}

fn parse_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let script_sel = selector("script")?;
    let Some(script) = doc.select(&script_sel).find(|element| {
        element
            .text()
            .collect::<String>()
            .to_lowercase()
            .contains("data-src")
    }) else {
        return Ok(Vec::new());
    };
    let source: String = script.text().collect();
    let Some(name) = IMAGE_ARRAY_NAME_RE
        .as_ref()
        .and_then(|re| re.captures(&source))
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
    else {
        return Ok(Vec::new());
    };
    let array = Regex::new(&format!(r"var {name}=\[([^\[]*)"))
        .map_err(|error| SourceError::Other(format!("invalid array regex: {error}")))?;
    let Some(content) = array
        .captures(&source)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
    else {
        return Ok(Vec::new());
    };
    let Some(url_re) = IMAGE_URL_RE.as_ref() else {
        return Ok(Vec::new());
    };
    Ok(url_re
        .find_iter(&content)
        .enumerate()
        .map(|(index, matched)| {
            let image_url = matched
                .as_str()
                .trim_start_matches('\'')
                .trim_end_matches('\'');
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_owned()),
                music_key: None,
            }
        })
        .collect())
}

#[async_trait]
impl Source for Mangakatana {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::build_preferences(self.current_server()))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.server.lock()
        {
            *guard = text;
        }
        Ok(Self::build_preferences(self.current_server()))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/manga/page/{page}"), false)
            .await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/page/{page}"), false)
            .await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, filters)?;
        let (doc, base) = self.get_doc(&url, true).await?;
        if is_manga_path(&base) {
            let mut manga = parse_details(&doc, &base, base.path())?;
            manga.initialized = true;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}{}", manga.url), false)
            .await?;
        let mut details = parse_details(&doc, &base, &manga.url)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}{}", chapter.url, self.server_suffix());
        let (doc, _base) = self.get_doc(&url, false).await?;
        parse_pages(&doc)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

fn is_manga_path(url: &Url) -> bool {
    let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
    segments.first() == Some(&"manga") && segments.get(1).is_some_and(|segment| *segment != "page")
}

fn has_body_children(doc: &Html) -> Result<bool, SourceError> {
    Ok(doc
        .select(&selector("body")?)
        .next()
        .is_some_and(|body| body.children().any(|node| node.value().is_element())))
}

#[cfg(not(target_arch = "wasm32"))]
async fn sleep_secs(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await;
}

#[cfg(target_arch = "wasm32")]
fn sleep_secs(secs: u64) -> std::future::Ready<()> {
    std::thread::sleep(Duration::from_secs(secs));
    std::future::ready(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_parsed_in_the_recorder_timezone() {
        assert_eq!(parse_date(Some("Aug-03-2018")), 1_533_229_200_000);
        assert_eq!(parse_date(Some("Feb-25-2018")), 1_519_491_600_000);
        assert_eq!(parse_date(Some("aug-03-2018")), 1_533_229_200_000);
        assert_eq!(parse_date(Some("nope")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn own_text_skips_child_elements() {
        let html = Html::parse_fragment(
            r#"<h3><a href="/x">Title here<span> - Update chapter 2</span></a></h3>"#,
        );
        let link = html.select(&selector("a").unwrap()).next().unwrap();
        assert_eq!(own_text(link), "Title here");
        assert_eq!(jsoup_text(link), "Title here - Update chapter 2");
    }

    #[test]
    fn element_text_joins_block_siblings_with_a_space() {
        let html = Html::parse_fragment("<div class=\"summary\"><p>a<br><br>b</p></div>");
        let paragraph = html
            .select(&selector(".summary > p").unwrap())
            .next()
            .unwrap();
        assert_eq!(jsoup_text(paragraph), "a b");
    }

    #[test]
    fn text_search_urls_carry_the_search_field() {
        let url = Mangakatana::search_url(2, "love", &[]).unwrap();
        assert_eq!(
            url,
            "https://mangakatana.com/page/2?search=love&search_by=book_name"
        );
    }

    #[test]
    fn empty_searches_carry_the_filter_params() {
        let url = Mangakatana::search_url(1, "", &[]).unwrap();
        assert_eq!(
            url,
            "https://mangakatana.com/manga/page/1?filter=1&include_mode=and&order=latest&chapters=1"
        );
    }

    #[test]
    fn genre_and_chapter_filters_are_folded_into_the_query() {
        let changes = vec![
            FilterChange {
                position: 3,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 6,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 9,
                text_state: Some("-1".to_owned()),
                ..FilterChange::default()
            },
        ];
        let url = Mangakatana::search_url(1, "", &changes).unwrap();
        assert_eq!(
            url,
            "https://mangakatana.com/manga/page/1?filter=1&include=action&include_mode=and&order=latest&status=1&chapters=e1"
        );
    }

    #[test]
    fn only_manga_pages_count_as_search_redirects() {
        let page = |path: &str| Url::parse(&format!("{BASE_URL}{path}")).expect("test url");
        assert!(is_manga_path(&page("/manga/aishiteru-uso-dakedo.10797")));
        assert!(!is_manga_path(&page("/manga/page/2")));
        assert!(!is_manga_path(&page("/manga")));
        assert!(!is_manga_path(&page("/page/2?search=love")));
    }
}
