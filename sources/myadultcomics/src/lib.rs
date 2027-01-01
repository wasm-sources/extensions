use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://myadultcomics.com";
const SOURCE_ID: i64 = 4_116_931_674_173_505_341;
const STATUS_COMPLETED: i32 = 2;

static PAGE_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"src=["'](books/[^"']+)["']"#).ok());

pub struct MyAdultComics {
    info: SourceInfo,
    net: Net,
}

impl MyAdultComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MyAdultComics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("MyAdultComics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((Html::parse_document(&decode(&response)), base))
    }
}

fn decode(response: &ext_common::Response) -> String {
    let charset = response
        .header("content-type")
        .and_then(|value| value.split("charset=").nth(1))
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or(value)
                .trim()
                .to_lowercase()
        });
    match charset.as_deref() {
        Some("windows-1251" | "cp1251") => {
            let (text, _, _) = encoding_rs::WINDOWS_1251.decode(&response.body);
            text.into_owned()
        }
        _ => response.text(),
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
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

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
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

fn text_info_tags(doc: &Html, marker: &str) -> Result<Option<String>, SourceError> {
    let paragraphs = selector("p.text_info_book")?;
    let links = selector("a")?;
    let Some(paragraph) = doc
        .select(&paragraphs)
        .find(|paragraph| jsoup_text(*paragraph).contains(marker))
    else {
        return Ok(None);
    };
    let tags: Vec<String> = paragraph.select(&links).map(jsoup_text).collect();
    Ok((!tags.is_empty()).then(|| tags.join(", ")))
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let containers = selector("td.list_container")?;
    let link_selector = selector("p.text_container > a")?;
    let image_selector = selector("img.fon_pic_img")?;
    let page_links = selector("td.tbl_page a")?;
    let mut mangas = Vec::new();
    for element in doc.select(&containers) {
        let Some(link) = element.select(&link_selector).next() else {
            return Err(SourceError::Other("missing list link".to_owned()));
        };
        let title = jsoup_text(link);
        let href = abs_url(base, link, "href");
        if href.is_empty() || title.is_empty() {
            continue;
        }
        let image = element.select(&image_selector).next();
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(title),
            thumbnail_url: image.map(|image| abs_url(base, image, "src")),
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    let has_next_page = doc
        .select(&page_links)
        .any(|link| jsoup_text(link).contains(">>"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_page_paths(doc: &Html) -> Vec<String> {
    let Ok(scripts) = selector("script") else {
        return Vec::new();
    };
    let Some(script) = doc
        .select(&scripts)
        .find(|script| script.text().collect::<String>().contains("let template"))
    else {
        return Vec::new();
    };
    let data: String = script.text().collect();
    let Some(regex) = PAGE_PATH.as_ref() else {
        return Vec::new();
    };
    regex
        .captures_iter(&data)
        .filter_map(|captures| captures.get(1))
        .map(|group| format!("/{}", group.as_str()))
        .collect()
}

fn poster_url(page_paths: &[String]) -> Option<String> {
    let first = page_paths.first()?;
    let raw = format!("{BASE_URL}{first}");
    let parsed = Url::parse(&raw).ok()?;
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    let before = segments.get(segments.len().checked_sub(2)?)?;
    let last = segments.last()?;
    let extension = last
        .rsplit_once('.')
        .map_or(*last, |(_, extension)| extension);
    Some(format!("{BASE_URL}/poster/{before}.{extension}"))
}

fn parse_details(doc: &Html, page_paths: &[String], manga: &SManga) -> Result<SManga, SourceError> {
    let title_selector = selector("h1#TOP")?;
    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let artist = text_info_tags(doc, "Artists:")?;
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let related = parse_manga_list(doc, &base)?.mangas;
    let related: Vec<Value> = related
        .iter()
        .map(|manga| {
            json!({
                "url": manga.url,
                "title": manga.title.clone().unwrap_or_default(),
                "thumbnailUrl": manga.thumbnail_url,
            })
        })
        .collect();
    let mut memo = Map::new();
    memo.insert("relatedMangas".to_owned(), Value::Array(related));
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url: poster_url(page_paths),
        genre: text_info_tags(doc, "Tags:")?,
        artist: artist.clone(),
        author: artist,
        status: STATUS_COMPLETED,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        memo,
        ..SManga::default()
    })
}

fn parse_chapter_list(location: &str, page_paths: &[String]) -> SChapter {
    let mut memo = Map::new();
    memo.insert(
        "pages".to_owned(),
        Value::Array(page_paths.iter().map(|path| json!(path)).collect()),
    );
    SChapter {
        url: strip_domain(location),
        name: "Gallery".to_owned(),
        date_upload: 0,
        memo,
        ..SChapter::default()
    }
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Use the text search field along with the type below.".to_owned(),
        },
        Filter::Select {
            name: "Search Type".to_owned(),
            values: ["Title", "Parody", "Character", "Tag", "Artist"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

fn selected_search_type(filters: &[FilterChange]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    match state {
        1 => "1",
        2 => "2",
        3 => "3",
        4 => "4",
        _ => "title",
    }
    .to_owned()
}

#[async_trait]
impl Source for MyAdultComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/index.php?page={page}"))
            .await?;
        parse_manga_list(&doc, &base)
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
        let search_type = selected_search_type(filters);
        let mut url = format!("{BASE_URL}/index.php?");
        if search_type == "title" {
            if !query.trim().is_empty() {
                url.push_str("name=");
                url.push_str(&encode_query_component(query));
                url.push('&');
            }
            url.push_str("search=yes&");
        } else {
            url.push_str("search=");
            url.push_str(&encode_query_component(query));
            url.push_str("&sort=");
            url.push_str(&search_type);
            url.push('&');
        }
        let _formatted = write!(url, "page={page}");
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (doc, _) = self.get_doc(&url).await?;
        let page_paths = parse_page_paths(&doc);
        Ok(MangaUpdate {
            manga: parse_details(&doc, &page_paths, &manga)?,
            chapters: vec![parse_chapter_list(&url, &page_paths)],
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
        let page_paths: Vec<String> = chapter
            .memo
            .get("pages")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let page_paths = if page_paths.is_empty() {
            let url = format!("{BASE_URL}{}", chapter.url);
            let (doc, _) = self.get_doc(&url).await?;
            parse_page_paths(&doc)
        } else {
            page_paths
        };
        Ok(page_paths
            .into_iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{path}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn encode_query_component(input: &str) -> String {
    use std::fmt::Write as _;
    input.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_paths_come_from_the_script_array() {
        let doc = Html::parse_document(
            r#"<html><body><script>let template = [
                '<img src="books/1/1.jpg">',
                "<img src='books/1/2.jpg'>",
            ];</script></body></html>"#,
        );
        assert_eq!(
            parse_page_paths(&doc),
            vec!["/books/1/1.jpg", "/books/1/2.jpg"]
        );
    }

    #[test]
    fn poster_names_use_the_folder_and_extension() {
        assert_eq!(
            poster_url(&["/books/1637/1.jpg".to_owned()]).as_deref(),
            Some("https://myadultcomics.com/poster/1637.jpg")
        );
        assert_eq!(poster_url(&[]), None);
    }

    #[test]
    fn domains_are_stripped_from_stored_urls() {
        assert_eq!(
            strip_domain("https://myadultcomics.com/read.php?i=1637"),
            "/read.php?i=1637"
        );
    }

    #[test]
    fn filters_list_the_search_types() {
        let filters = filter_list();
        assert_eq!(filters.len(), 2);
        match filters.get(1).unwrap() {
            Filter::Select { name, values, .. } => {
                assert_eq!(name, "Search Type");
                assert_eq!(values.len(), 5);
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("expected select"),
        }
    }

    #[test]
    fn search_types_map_to_their_values() {
        let change = FilterChange {
            position: 1,
            select_state: Some(3),
            ..FilterChange::default()
        };
        assert_eq!(selected_search_type(&[change]), "3");
        assert_eq!(selected_search_type(&[]), "title");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
