#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwa210.com";
const SOURCE_ID: i64 = 3_248_855_109_192_504_827;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: &[(&str, &str)] = &[
    ("Update", "-updated_at"),
    ("Newest", "-created_at"),
    ("Oldest", "created_at"),
    ("Popular", "-views"),
    ("A-Z", "name"),
    ("Z-A", "-name"),
];

const SEARCH_TYPES: &[(&str, &str)] = &[
    ("Name", "name"),
    ("Artist", "artist"),
    ("Doujinshi", "doujinshi"),
];

static BACKGROUND_IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"url\(['"]?(.*?)['"]?\)"#).ok());

const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

pub struct Manhwa210 {
    info: SourceInfo,
    net: Net,
}

impl Manhwa210 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manhwa210".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manhwa210 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn search_url(sort: &str, page: i32) -> Result<Url, SourceError> {
        let raw = format!("{BASE_URL}/search");
        let mut url = Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid url {raw}: {error}")))?;
        url.query_pairs_mut()
            .append_pair("sort", sort)
            .append_pair("page", &page.to_string());
        Ok(url)
    }

    async fn manga_list(&self, url: Url, page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let card_sel = parse_selector("div.manga-vertical")?;
        let link_sel = parse_selector("div.p-2 a")?;
        let cover_sel = parse_selector(".cover")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let Some(link) = card.select(&link_sel).next() else {
                return Err(SourceError::Other("missing manga link".to_owned()));
            };
            let thumbnail_url = card.select(&cover_sel).next().and_then(background_image);
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let next_sel = Selector::parse(&format!(
            "a.page-link[href*='page={}']",
            page.saturating_add(1)
        ))
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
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

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(name) if name.name() == "br" => Some(" "),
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

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            out
        },
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn background_image(el: ElementRef<'_>) -> Option<String> {
    BACKGROUND_IMAGE_RE
        .as_ref()?
        .captures(el.attr("style")?)?
        .get(1)
        .map(|capture| capture.as_str().to_owned())
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw, DATE_FORMAT)
        .ok()
        .and_then(|naive| Local.from_local_datetime(&naive).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let escaped = line
            .chars()
            .fold(String::with_capacity(line.len()), |mut acc, c| {
                if matches!(c, '\\' | '*' | '_' | '[' | ']' | '<') {
                    acc.push('\\');
                }
                acc.push(c);
                acc
            });
        if starts_markdown_block(&escaped) {
            out.push('\\');
        }
        out.push_str(&escaped);
    }
    out
}

fn starts_markdown_block(line: &str) -> bool {
    let mut chars = line.chars();
    match chars.next() {
        Some('>' | '#') => true,
        Some('-' | '+') => chars.next().is_none_or(|next| next == ' '),
        _ => false,
    }
}

fn description(doc: &Html) -> Result<Option<String>, SourceError> {
    let plot_sel = parse_selector("div.py-4")?;
    let mut texts = Vec::new();
    for block in doc.select(&plot_sel) {
        let has_plot_title = block.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "p"
                && child.value().classes().any(|class| class == "text-lg")
                && own_text(child).to_lowercase().contains("plot")
        });
        if !has_plot_title {
            continue;
        }
        for child in block.children().filter_map(ElementRef::wrap) {
            if child.value().name() == "p"
                && !child.value().classes().any(|class| class == "text-lg")
            {
                texts.push(jsoup_text(child));
            }
        }
    }
    let text = texts.join("\n\n");
    let text = text.trim();
    Ok((!text.is_empty()).then(|| escape_markdown(text)))
}

fn info_row<'a>(doc: &'a Html, label: &str) -> Option<ElementRef<'a>> {
    let needle = label.to_lowercase();
    let row_sel = Selector::parse("div.mt-2").ok()?;
    doc.select(&row_sel).find(|div| {
        div.children().filter_map(ElementRef::wrap).any(|child| {
            child
                .value()
                .classes()
                .any(|class| class == "text-gray-500")
                && own_text(child).to_lowercase().contains(&needle)
        })
    })
}

fn links_text(row: Option<ElementRef<'_>>) -> Option<String> {
    let row = row?;
    let sel = Selector::parse("a").ok()?;
    let text = row
        .select(&sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    (!text.is_empty()).then_some(text)
}

fn chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector("ul.overflow-y-auto > a[href*='/manga/']")?;
    let name_sel = parse_selector("span.text-ellipsis")?;
    let time_sel = parse_selector("span.timeago")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let Some(name) = link.select(&name_sel).next().map(jsoup_text) else {
            return Err(SourceError::Other("missing chapter name".to_owned()));
        };
        let date = link
            .select(&time_sel)
            .next()
            .and_then(|time| time.attr("datetime"));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            date_upload: parse_date(date),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for Manhwa210 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 3,
            },
            Filter::Select {
                name: "Search by".to_owned(),
                values: SEARCH_TYPES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        self.manga_list(Self::search_url("-views", page)?, page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(Self::search_url("-updated_at", page)?, page)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = selection(filters, 0)
            .and_then(|index| SORTS.get(index))
            .map_or("-views", |(_, value)| *value);
        let search_type = selection(filters, 1)
            .and_then(|index| SEARCH_TYPES.get(index))
            .map_or("name", |(_, value)| *value);
        let mut url = Self::search_url(sort, page)?;
        if !query.trim().is_empty() {
            url.query_pairs_mut()
                .append_pair(&format!("filter[{search_type}]"), query.trim());
        }
        self.manga_list(url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        let title_sel = parse_selector("span.grow.text-lg")?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let cover_sel = parse_selector(".cover-frame .cover")?;
        let status_sel = parse_selector("a")?;
        let status = info_row(&doc, "Status")
            .and_then(|row| row.select(&status_sel).next())
            .map(jsoup_text)
            .map_or(0, |text| status_code(&text.to_lowercase()));
        let author = links_text(info_row(&doc, "Artist"));
        let alt_selector = parse_selector("span:not(.text-gray-500)")?;
        let details = SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url: doc.select(&cover_sel).next().and_then(background_image),
            author: author.clone(),
            artist: author,
            alt_titles: info_row(&doc, "Alt name")
                .and_then(|row| row.select(&alt_selector).next())
                .map(jsoup_text)
                .map_or_else(Vec::new, |s| {
                    s.split(" / ")
                        .filter(|v| *v != "N/A")
                        .map(str::to_owned)
                        .collect()
                }),
            genres: links_text(info_row(&doc, "Genres"))
                .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
            genre: links_text(info_row(&doc, "Genres")),
            status,
            description: description(&doc)?,
            initialized: true,
            ..SManga::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list(&doc, &base)?,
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
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let image_sel = parse_selector("div.text-center > img.lazy")?;
        Ok(doc
            .select(&image_sel)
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
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

fn selection(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn status_code(status: &str) -> i32 {
    match status {
        "completed" => 2,
        "ongoing" => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_as_local_times() {
        assert_eq!(parse_date(Some("2026-02-23 07:25:33")), 1_771_806_333_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("  ")), 0);
        assert_eq!(parse_date(Some("2026-02-23")), 0);
    }

    #[test]
    fn background_images_are_read_from_the_style() {
        let doc = Html::parse_document(
            r#"<div class="cover" style="background-image: url('https://img.example/1.jpg')"></div>"#,
        );
        let el = doc
            .select(&Selector::parse(".cover").unwrap())
            .next()
            .unwrap();
        assert_eq!(
            background_image(el).as_deref(),
            Some("https://img.example/1.jpg")
        );
    }

    #[test]
    fn block_markers_are_escaped_at_line_starts() {
        assert_eq!(escape_markdown("# title\n- item"), "\\# title\n\\- item");
        assert_eq!(escape_markdown("a *b* [c]"), "a \\*b\\* \\[c\\]");
    }

    #[test]
    fn search_urls_match_the_site_parameters() {
        let url = Manhwa210::search_url("-views", 2).unwrap();
        assert_eq!(
            url.as_str(),
            "https://manhwa210.com/search?sort=-views&page=2"
        );
    }

    #[test]
    fn selections_fall_back_to_the_filter_defaults() {
        assert_eq!(selection(&[], 0), None);
        let changes = vec![FilterChange {
            position: 0,
            select_state: Some(5),
            ..FilterChange::default()
        }];
        assert_eq!(selection(&changes, 0), Some(5));
    }
}
