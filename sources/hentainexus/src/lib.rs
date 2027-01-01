#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod html;
mod reader;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_day_start_ms;
use crate::html::{abs_url, doc_base_url, jsoup_text, own_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentainexus.com";
const SOURCE_ID: i64 = 7_719_798_645_438_596_394;
const POPULAR_NOW_PATH: &str = "/explore/hot";
const PREFIX_ID_SEARCH: &str = "id:";
const PREF_IMAGE_FORMAT: &str = "pref_image_format";
const DEFAULT_IMAGE_FORMAT: &str = "webp";

const ADV_FILTERS: [(&str, &str); 8] = [
    ("Tags", "tag"),
    ("Artists", "artist"),
    ("Authors", "author"),
    ("Circles", "circle"),
    ("Events", "event"),
    ("Parodies", "parody"),
    ("Magazines", "magazine"),
    ("Publishers", "publisher"),
];
const OFFSET_FILTER_POSITION: usize = 10;
const DESCRIPTION_KEYS: [&str; 7] = [
    "Circle",
    "Event",
    "Magazine",
    "Parody",
    "Publisher",
    "Pages",
    "Favorites",
];
const IMAGE_FORMATS: [(&str, &str); 3] =
    [("source", "Original"), ("webp", "WebP"), ("avif", "AVIF")];

pub struct Hentainexus {
    info: SourceInfo,
    net: Net,
    image_format: Mutex<String>,
}

impl Hentainexus {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiNexus".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("HentaiNexus ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            image_format: Mutex::new(DEFAULT_IMAGE_FORMAT.to_owned()),
        }
    }

    fn image_format(&self) -> String {
        self.image_format
            .lock()
            .map_or_else(|_| DEFAULT_IMAGE_FORMAT.to_owned(), |guard| guard.clone())
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response.url))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn preferences(&self) -> Vec<Preference> {
        vec![Preference::ListPreference {
            key: Some(PREF_IMAGE_FORMAT.to_owned()),
            title: Some("Image Quality".to_owned()),
            summary: Some("%s\nOriginal quality requires a user account.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.image_format()),
            default: Some(DEFAULT_IMAGE_FORMAT.to_owned()),
            entries: IMAGE_FORMATS
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            entry_values: IMAGE_FORMATS
                .iter()
                .map(|(value, _)| (*value).to_owned())
                .collect(),
        }]
    }
}

fn image_field(format: &str) -> &'static str {
    match format {
        "source" => "image_source",
        "avif" => "image_avif",
        _ => "image_fallback",
    }
}

fn image_format_label(format: &str) -> String {
    IMAGE_FORMATS
        .iter()
        .find(|(value, _)| *value == format)
        .map_or_else(|| format.to_owned(), |(_, label)| (*label).to_owned())
}

fn filter_text(filters: &[FilterChange], position: usize) -> String {
    filters
        .iter()
        .rev()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn combine_query(filters: &[FilterChange]) -> String {
    let mut query = String::new();
    for (index, (_, key)) in ADV_FILTERS.iter().enumerate() {
        let text = filter_text(filters, index + 1).replace('"', "");
        for entry in text.split(',') {
            let entry = entry.trim();
            let exclude = entry.starts_with('-');
            let text = entry.strip_prefix('-').map_or(entry, str::trim).trim();
            if text.is_empty() {
                continue;
            }
            if exclude {
                query.push('-');
            }
            query.push_str(key);
            query.push_str(":\"");
            query.push_str(text);
            query.push_str("\" ");
        }
    }
    query
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn search_url(actual_page: i32, query: &str) -> String {
    let path = if actual_page > 1 {
        format!("/page/{actual_page}")
    } else {
        String::from("/")
    };
    format!("{BASE_URL}{path}?q={}", encode_query(query))
}

fn cell_after<'a>(table: ElementRef<'a>, label: &str) -> Option<ElementRef<'a>> {
    let label = label.to_lowercase();
    let selector = parse_selector("td.viewcolumn").ok()?;
    let cell = table
        .select(&selector)
        .find(|cell| jsoup_text(*cell).to_lowercase().contains(&label))?;
    let parent = ElementRef::wrap(cell.parent()?)?;
    let mut found = false;
    for child in parent.children().filter_map(ElementRef::wrap) {
        if child.id() == cell.id() {
            found = true;
            continue;
        }
        if found && child.value().name() == "td" {
            return Some(child);
        }
    }
    None
}

fn joined_own_text(table: ElementRef<'_>, label: &str) -> String {
    let Ok(selector) = parse_selector("a") else {
        return String::new();
    };
    cell_after(table, label).map_or_else(String::new, |cell| {
        cell.select(&selector)
            .map(own_text)
            .collect::<Vec<_>>()
            .join(", ")
    })
}

fn parse_list(doc: &Html, base: &Url, response_url: &str) -> Result<MangasPage, SourceError> {
    let column_sel = parse_selector(".container .column")?;
    let link_sel = parse_selector("a")?;
    let title_sel = parse_selector(".card-header-title")?;
    let image_sel = parse_selector(".card-image img")?;
    let mut mangas = Vec::new();
    for column in doc.select(&column_sel) {
        let link = column
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing entry link".to_owned()))?;
        let title = column
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing entry title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: column
                .select(&image_sel)
                .next()
                .map(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    let is_popular_now = Url::parse(response_url).is_ok_and(|url| url.path() == POPULAR_NOW_PATH);
    let next_sel = parse_selector("a.pagination-next[href]")?;
    let has_next_page = is_popular_now || doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_description(table: ElementRef<'_>) -> String {
    let mut description = String::new();
    for key in DESCRIPTION_KEYS {
        let Some(cell) = cell_after(table, key) else {
            continue;
        };
        let mut value = own_text(cell);
        if value.is_empty() {
            let Ok(selector) = parse_selector("a") else {
                continue;
            };
            let Some(link) = cell.select(&selector).next() else {
                continue;
            };
            value = own_text(link);
        }
        description.push_str(key);
        description.push_str(": ");
        description.push_str(&value);
        description.push('\n');
    }
    if let Some(cell) = cell_after(table, "Description") {
        description.push('\n');
        description.push_str(&jsoup_text(cell));
    }
    description.trim().to_owned()
}

fn parse_manga(doc: &Html, _base: &Url, response_url: &str) -> Result<MangaUpdate, SourceError> {
    let table_sel = parse_selector(".view-page-details")?;
    let table = doc
        .select(&table_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga details table".to_owned()))?;

    let title_sel = parse_selector("h1.title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    let artist = joined_own_text(table, "Artist");
    let circle = joined_own_text(table, "Circle");
    let author = {
        let author = joined_own_text(table, "Author");
        if author.is_empty() {
            if circle.is_empty() {
                artist.clone()
            } else {
                circle
            }
        } else {
            author
        }
    };

    let tag_sel = parse_selector("span.tag a")?;
    let tag_count =
        Regex::new(r"\s*\([0-9,]+\)$").map_err(|error| SourceError::Other(error.to_string()))?;
    let genre = table
        .select(&tag_sel)
        .map(|tag| tag_count.replace(&jsoup_text(tag), "").into_owned())
        .collect::<Vec<_>>()
        .join(", ");
    let genre = if genre.is_empty() { None } else { Some(genre) };

    let thumbnail_url = doc
        .select(&parse_selector("figure.image img")?)
        .next()
        .and_then(|image| image.attr("src"))
        .map(str::to_owned);

    let date_upload = parse_day_start_ms(
        cell_after(table, "Published")
            .map(|cell| jsoup_text(cell))
            .as_deref(),
    );

    let id = Url::parse(response_url)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.next_back().map(str::to_owned))
        })
        .ok_or_else(|| SourceError::Other("missing manga id".to_owned()))?;

    let manga = SManga {
        title: Some(jsoup_text(title)),
        artist: Some(artist),
        author: Some(author),
        description: Some(parse_description(table)),
        genre,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        thumbnail_url,
        initialized: true,
        ..SManga::default()
    };
    let chapter = SChapter {
        url: format!("/read/{id}"),
        name: "Chapter".to_owned(),
        date_upload,
        ..SChapter::default()
    };
    Ok(MangaUpdate {
        manga,
        chapters: vec![chapter],
        related: None,
    })
}

#[async_trait]
impl Source for Hentainexus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![Filter::Header {
            name: "Separate items with commas (,)\nPrepend with dash (-) to exclude".to_owned(),
        }];
        for (name, _) in ADV_FILTERS {
            filters.push(Filter::Text {
                name: name.to_owned(),
                default: String::new(),
            });
        }
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Text {
            name: "Offset results by # pages".to_owned(),
            default: String::new(),
        });
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::preferences(self))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.image_format.lock()
        {
            *guard = text;
        }
        Ok(Self::preferences(self))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return self.search(page - 1, "sort:popular", &[]).await;
        }
        let (doc, base, response_url) = self
            .get_doc(format!("{BASE_URL}{POPULAR_NOW_PATH}"))
            .await?;
        parse_list(&doc, &base, &response_url)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let path = if page > 1 {
            format!("/page/{page}")
        } else {
            String::from("/")
        };
        let (doc, base, response_url) = self.get_doc(format!("{BASE_URL}{path}")).await?;
        parse_list(&doc, &base, &response_url)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(id) = query.strip_prefix(PREFIX_ID_SEARCH) {
            let (doc, base, response_url) = self.get_doc(format!("{BASE_URL}/view/{id}")).await?;
            let mut update = parse_manga(&doc, &base, &response_url)?;
            update.manga.url = format!("/view/{id}");
            return Ok(MangasPage {
                mangas: vec![update.manga],
                has_next_page: false,
            });
        }
        let offset: i32 = filter_text(filters, OFFSET_FILTER_POSITION)
            .trim()
            .parse()
            .unwrap_or(0);
        let combined = format!("{}{}", combine_query(filters), query);
        let url = search_url(page + offset, combined.trim());
        let (doc, base, response_url) = self.get_doc(url).await?;
        parse_list(&doc, &base, &response_url)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, response_url) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        parse_manga(&doc, &base, &response_url)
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
        let (doc, _base, _response_url) =
            self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let script_sel = parse_selector("script")?;
        let script = doc
            .select(&script_sel)
            .find(|script| {
                script
                    .text()
                    .collect::<String>()
                    .to_lowercase()
                    .contains("initreader")
            })
            .ok_or_else(|| {
                SourceError::Other(
                    "Could not find initReader script; the page structure may have changed"
                        .to_owned(),
                )
            })?;
        let raw: String = script.text().collect();
        let decoded = reader::init_reader_data(&raw)
            .ok_or_else(|| SourceError::Other("Could not decode the reader data".to_owned()))?;
        let data: serde_json::Value = serde_json::from_str(&decoded)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let images: Vec<&serde_json::Value> = data.as_array().map_or_default(|items| {
            items
                .iter()
                .filter(|item| {
                    item.get("type").and_then(serde_json::Value::as_str) == Some("image")
                })
                .collect()
        });
        if images.is_empty() {
            return Ok(Vec::new());
        }

        let format = self.image_format();
        let field = image_field(&format);
        if images
            .first()
            .ok_or_else(|| SourceError::Other("invalid images index".to_owned()))?
            .get(field)
            .is_none_or(serde_json::Value::is_null)
        {
            let label = image_format_label(&format);
            return Err(SourceError::Other(format!(
                "Selected quality '{label}' is not available. Login or select another quality."
            )));
        }

        images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let url = image
                    .get(field)
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url.to_owned()),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

    fn text_filter(position: i32, text: &str) -> FilterChange {
        FilterChange {
            position,
            text_state: Some(text.to_owned()),
            ..FilterChange::default()
        }
    }

    #[test]
    fn combines_quoted_keywords_and_exclusions() {
        let filters = vec![
            text_filter(1, "big areolae, -ugly"),
            text_filter(6, " original work ,"),
            text_filter(10, "2"),
        ];
        assert_eq!(
            combine_query(&filters),
            "tag:\"big areolae\" -tag:\"ugly\" parody:\"original work\" "
        );
    }

    #[test]
    fn queries_are_percent_encoded_like_okhttp() {
        assert_eq!(encode_query("sort:popular"), "sort%3Apopular");
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("parody:\"x\""), "parody%3A%22x%22");
    }

    #[test]
    fn search_urls_use_the_page_segment_only_after_page_one() {
        assert_eq!(
            search_url(1, "sort:popular"),
            "https://hentainexus.com/?q=sort%3Apopular"
        );
        assert_eq!(
            search_url(2, "love"),
            "https://hentainexus.com/page/2?q=love"
        );
    }
}
