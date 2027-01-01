#[cfg(target_arch = "wasm32")]
mod wasm;

mod nextjs;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Element, ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::nextjs::extract_nextjs_html;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://rouman5.com";
const SOURCE_ID: i64 = 3_647_420_805_839_021_718;
const NAME: &str = "肉漫屋";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "自定义基础 URL";
const CUSTOM_URL_DIALOG: &str = "留空则使用默认 URL";
const UPDATE_SECTION: &str = "最近更新";
const DATE_PATTERN: &str = "%m/%d/%Y";
const TAIPEI_OFFSET_SECONDS: i32 = 8 * 3600;
const STATUS_POSITION: i32 = 1;
const ALIAS_LABEL: &str = "別名: ";
const AUTHOR_KEY: &str = "作者";
const STATUS_KEY: &str = "狀態";
const REGION_KEY: &str = "地區";
const UPDATED_KEY: &str = "更新";

const STATUS_LABELS: &[&str] = &["全部", "連載中", "已完結"];

#[derive(Deserialize)]
struct ChapterPages {
    #[serde(rename = "imagePaths")]
    image_paths: Vec<String>,
}

pub struct Roumanwu {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
}

impl Roumanwu {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    fn books_url(&self, page: i32, continued: Option<bool>) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/books", self.base_url()))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &(page - 1).to_string());
            if let Some(continued) = continued {
                pairs.append_pair("continued", if continued { "true" } else { "false" });
            }
        }
        Ok(url.to_string())
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        let document = Html::parse_document(&body);
        let final_url = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, final_url, body))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"books") {
            return Ok(None);
        }
        let Some(id) = segments.get(1).filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        let (document, final_url, _) = self
            .get_doc(&format!("{}/books/{id}", self.base_url()))
            .await?;
        let mut manga = parse_manga_details(&document, &final_url)?;
        manga.initialized = true;
        Ok(Some(manga))
    }

    fn preferences_list(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_DIALOG.to_owned()),
            text: None,
        }]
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn entries_of<'a, I>(entries: I, base: &Url) -> Result<Vec<SManga>, SourceError>
where
    I: Iterator<Item = ElementRef<'a>>,
{
    let title_selector = selector("h3")?;
    let image_selector = selector("img")?;
    let mut mangas = Vec::new();
    for entry in entries {
        let Some(title) = entry.select(&title_selector).next() else {
            continue;
        };
        let Some(image) = entry.select(&image_selector).next() else {
            continue;
        };
        mangas.push(SManga {
            title: Some(jsoup_text(title)),
            url: entry.attr("href").unwrap_or_default().to_owned(),
            thumbnail_url: Some(abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn has_next_page(document: &Html) -> Result<bool, SourceError> {
    let Some(pagination) = document
        .select(&selector(".site-pagination-mobile")?)
        .next()
    else {
        return Ok(false);
    };
    let text = jsoup_text(pagination);
    let parts: Vec<&str> = text.split('/').collect();
    let Some(current) = parts
        .first()
        .and_then(|part| part.trim().parse::<i32>().ok())
    else {
        return Ok(false);
    };
    let Some(total) = parts
        .get(1)
        .and_then(|part| part.trim().parse::<i32>().ok())
    else {
        return Ok(false);
    };
    Ok(current < total)
}

fn parse_manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    Ok(MangasPage {
        mangas: entries_of(document.select(&selector("a.site-comic")?), base)?,
        has_next_page: has_next_page(document)?,
    })
}

fn parse_home_page(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let home = document
        .select(&selector("div.site-home")?)
        .next()
        .ok_or_else(npe)?;
    let heading_selector = selector(".site-section-heading")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for section in home.children().filter_map(ElementRef::wrap) {
        let heading = section
            .select(&heading_selector)
            .next()
            .map_or_default(jsoup_text);
        if !heading.contains(UPDATE_SECTION) {
            continue;
        }
        for manga in entries_of(section.select(&selector("a.site-comic")?), base)? {
            if !mangas.iter().any(|seen| seen.url == manga.url) {
                mangas.push(manga);
            }
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn book_data(info: ElementRef<'_>) -> Result<Vec<(String, String)>, SourceError> {
    let mut data: Vec<(String, String)> = Vec::new();
    for term in info.select(&selector("dl.site-book-data dt")?) {
        let key = jsoup_text(term);
        let value = term.next_sibling_element().map_or_default(jsoup_text);
        if let Some(existing) = data.iter_mut().find(|(seen, _)| *seen == key) {
            existing.1 = value;
        } else {
            data.push((key, value));
        }
    }
    Ok(data)
}

fn data_value<'a>(data: &'a [(String, String)], key: &str) -> Option<&'a str> {
    data.iter()
        .find(|(term, _)| term == key)
        .map(|(_, value)| value.as_str())
}

fn parse_manga_details(document: &Html, final_url: &Url) -> Result<SManga, SourceError> {
    let info = document
        .select(&selector("div.site-book-info")?)
        .next()
        .ok_or_else(npe)?;
    let title = info
        .select(&selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(npe)?;
    let cover = document
        .select(&selector("img.site-detail-cover")?)
        .next()
        .ok_or_else(npe)?;
    let thumbnail_url = abs_url(final_url, cover, "src");
    let alias = info
        .select(&selector("p.site-book-alias")?)
        .next()
        .map(jsoup_text)
        .filter(|alias| !alias.is_empty() && *alias != title);
    let synopsis = document
        .select(&selector("div.site-book-synopsis")?)
        .next()
        .map_or_default(jsoup_text);
    let mut description = String::new();
    if let Some(ref alias) = alias {
        description.push_str(ALIAS_LABEL);
        description.push_str(alias);
        description.push_str("\n\n");
    }
    description.push_str(&synopsis);
    let alt_titles = alias.into_iter().collect();

    let data = book_data(info)?;
    let author = data_value(&data, AUTHOR_KEY).map(str::to_owned);
    let status = match data_value(&data, STATUS_KEY) {
        Some(state) if state.starts_with("連載中") => 1,
        Some(state) if state.starts_with("已完結") => 2,
        _ => 0,
    };
    let mut genres: Vec<String> = Vec::new();
    if let Some(region) = data_value(&data, REGION_KEY).filter(|region| !region.is_empty()) {
        genres.push(region.to_owned());
    }
    if let Some(eyebrow) = info.select(&selector("p.site-eyebrow")?).next() {
        let text = jsoup_text(eyebrow);
        let before = text.split('/').next().unwrap_or_default().trim();
        if !before.is_empty() {
            genres.push(before.to_owned());
        }
    }

    let mut path = final_url.path().to_owned();
    if let Some(query) = final_url.query() {
        path.push('?');
        path.push_str(query);
    }
    Ok(SManga {
        url: path,
        title: Some(title),
        thumbnail_url: Some(thumbnail_url),
        author,
        description: Some(description),
        genre: Some(genres.join(", ")),
        status,
        alt_titles,
        ..SManga::default()
    })
}

fn parse_chapter_date(document: &Html) -> Result<i64, SourceError> {
    let mut updated = None;
    for term in document.select(&selector("dl.site-book-data dt")?) {
        if !jsoup_text(term).contains(UPDATED_KEY) {
            continue;
        }
        if let Some(value) = term.next_sibling_element()
            && value.value().name() == "dd"
        {
            updated = Some(jsoup_text(value));
            break;
        }
    }
    let Some(updated) = updated else {
        return Ok(0);
    };
    let Ok(date) = NaiveDate::parse_from_str(updated.trim(), DATE_PATTERN) else {
        return Ok(0);
    };
    let Some(offset) = FixedOffset::east_opt(TAIPEI_OFFSET_SECONDS) else {
        return Ok(0);
    };
    Ok(date
        .and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |value| value.timestamp_millis()))
}

fn parse_chapter_list(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for link in document.select(&selector("a.site-chapter-link")?) {
        let name = link
            .select(&selector("span")?)
            .next()
            .and_then(|title| title.attr("title"))
            .ok_or_else(npe)?
            .to_owned();
        chapters.push(SChapter {
            url: link.attr("href").unwrap_or_default().to_owned(),
            name,
            ..SChapter::default()
        });
    }
    chapters.reverse();
    if let Some(first) = chapters.first_mut() {
        let date = parse_chapter_date(document)?;
        if date != 0 {
            first.date_upload = date;
        }
    }
    Ok(chapters)
}

fn status_filter(filters: &[FilterChange]) -> Option<bool> {
    let state = filters
        .iter()
        .find(|change| change.position == STATUS_POSITION)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    match state {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

fn nextjs_pages(html: &str) -> Result<Vec<Page>, SourceError> {
    let predicate = |value: &Value| {
        value
            .as_object()
            .is_some_and(|object| object.contains_key("imagePaths"))
    };
    match extract_nextjs_html(html, &predicate)? {
        Some(found) => Ok(serde_json::from_value::<ChapterPages>(found)
            .map_or_else(|_| Vec::new(), |pages| to_pages(&pages.image_paths))),
        None => Ok(Vec::new()),
    }
}

fn to_pages(paths: &[String]) -> Vec<Page> {
    paths
        .iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url.clone()),
            music_key: None,
        })
        .collect()
}

fn tanstack_pages(body: &str) -> Result<Vec<Page>, SourceError> {
    let Some(marker) = body.find("imagePaths:") else {
        return Ok(Vec::new());
    };
    let Some(rel_start) = body[marker..].find("=[") else {
        return Ok(Vec::new());
    };
    let array_start = marker + rel_start + 1;
    let Some(rel_end) = body[array_start..].find(']') else {
        return Ok(Vec::new());
    };
    let array_end = array_start + rel_end;
    let paths: Vec<String> = serde_json::from_str(&body[array_start..=array_end])
        .map_err(|error| SourceError::Other(format!("json: {error}")))?;
    Ok(to_pages(&paths))
}

fn sanitize_base_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(DEFAULT_BASE_URL.to_owned());
    }
    let url = Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

#[async_trait]
impl Source for Roumanwu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "提示：搜尋時篩選無效".to_owned(),
            },
            Filter::Select {
                name: "狀態".to_owned(),
                values: STATUS_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(raw) = value
            && let Some(url) = sanitize_base_url(&raw)
            && let Ok(mut base_url) = self.base_url.lock()
        {
            *base_url = url;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, final_url, _) = self.get_doc(&self.books_url(page, None)?).await?;
        parse_manga_list(&document, &final_url)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, final_url, _) = self.get_doc(&format!("{}/home", self.base_url())).await?;
        parse_home_page(&document, &final_url)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let url = if query.is_empty() {
            self.books_url(page, status_filter(filters))?
        } else {
            let mut url = Url::parse(&format!("{}/search", self.base_url()))
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("term", query);
                pairs.append_pair("page", &(page - 1).to_string());
            }
            url.to_string()
        };
        let (document, final_url, _) = self.get_doc(&url).await?;
        parse_manga_list(&document, &final_url)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, final_url, _) = self
            .get_doc(&format!("{}{}", self.base_url(), manga.url))
            .await?;
        let mut details = parse_manga_details(&document, &final_url)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapter_list(&document)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{}{}", self.base_url(), manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{}{}", self.base_url(), chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, _final_url, body) = self
            .get_doc(&format!("{}{}", self.base_url(), chapter.url))
            .await?;
        drop(document);
        let pages = nextjs_pages(&body)?;
        if !pages.is_empty() {
            return Ok(pages);
        }
        tanstack_pages(&body)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_lists_use_zero_based_pages() -> Result<(), SourceError> {
        let roumanwu = Roumanwu::new("zh", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            roumanwu.books_url(1, None)?,
            "https://rouman5.com/books?page=0"
        );
        assert_eq!(
            roumanwu.books_url(2, Some(true))?,
            "https://rouman5.com/books?page=1&continued=true"
        );
        assert_eq!(
            roumanwu.books_url(1, Some(false))?,
            "https://rouman5.com/books?page=0&continued=false"
        );
        Ok(())
    }

    #[test]
    fn base_url_edits_are_sanitized() {
        assert_eq!(
            sanitize_base_url("  "),
            Some("https://rouman5.com".to_owned())
        );
        assert_eq!(
            sanitize_base_url("https://roum29.xyz/dizhi?x=1"),
            Some("https://roum29.xyz".to_owned())
        );
        assert_eq!(sanitize_base_url("not a url"), None);
        assert_eq!(sanitize_base_url("ftp://example.com"), None);
    }

    #[test]
    fn tanstack_pages_read_the_hydration_array() -> Result<(), SourceError> {
        let body = r#"book:$R[24]={id:"x"},imagePaths:$R[26]=["a.jpg","b.jpg"],total:2"#;
        let pages = tanstack_pages(body)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("b.jpg")
        );
        assert_eq!(tanstack_pages("nothing here")?.len(), 0);
        assert_eq!(tanstack_pages("imagePaths:x")?.len(), 0);
        Ok(())
    }

    #[test]
    fn pagination_reads_the_mobile_counter() -> Result<(), SourceError> {
        let html = Html::parse_document(
            "<span class=\"site-pagination-mobile\">1<!-- --> / <!-- -->105</span>",
        );
        assert!(has_next_page(&html)?);
        let last = Html::parse_document("<span class=\"site-pagination-mobile\">105 / 105</span>");
        assert!(!has_next_page(&last)?);
        assert!(!has_next_page(&Html::parse_document("<div></div>"))?);
        Ok(())
    }
}
