#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod languages;
mod markdown;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BookReaderDto, FileDto, ItemDto, SearchDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://archive.org";
const SOURCE_ID: i64 = 1_829_328_537_302_010_998;
const PAGE_SIZE: i32 = 50;
const MAX_RESULTS: i32 = 10_000;
const REMOVED_ITEM: &str = "This item is no longer on the Internet Archive";
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp"];

const COLLECTIONS: &[(&str, Option<&str>)] = &[
    ("Comic Books and Graphic Novels", Some("comics")),
    ("The Manga Library", Some("manga_library")),
    ("Manga: Unsorted Collection", Some("manga_unsorted")),
    ("Dojinshi", Some("manga_dojinshi")),
    (
        "Manga: Artbooks and Art Collections",
        Some("manga_artbooks"),
    ),
    ("Anime and Manga Magazines", Some("animemangamagazines")),
    ("Webcomic Universe", Some("webcomicuniverse")),
    ("SmackJeeves Web Comics", Some("smackjeeves-web-comics")),
    ("Adult and Mature Comics", Some("adultcomics")),
    ("Adult-Oriented Manga", Some("adultmanga")),
    ("All collections", None),
];

const SORTS: &[(&str, &str); 7] = &[
    ("Weekly views", "week"),
    ("All-time views", "downloads"),
    ("Date archived", "addeddate"),
    ("Date published", "date"),
    ("Title", "titleSorter"),
    ("Creator", "creatorSorter"),
    ("Rating", "avg_rating"),
];

const FIELDS: &[(i32, &str)] = &[(3, "creator"), (4, "subject"), (5, "language")];

const SORT_POSITION: i32 = 1;
const COLLECTION_POSITION: i32 = 0;
const FIELD_NAMES: &[&str] = &["Creator", "Subject", "Language"];

pub struct InternetArchive {
    info: SourceInfo,
    net: Net,
}

impl InternetArchive {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Internet Archive".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Internet Archive ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn xhr(&self, request: Request) -> Result<Response, SourceError> {
        self.net
            .send(request.header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()
    }

    async fn get_item(&self, identifier: &str) -> Result<ItemDto, SourceError> {
        let url = format!("{BASE_URL}/metadata/{}", encode_path_segment(identifier));
        let response = self.xhr(Request::get(url)).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        sort_default: usize,
    ) -> Result<MangasPage, SourceError> {
        let terms = search_terms(query, filters);
        let sort = sort_parameter(filters, sort_default);
        let url = search_url(&terms, &sort, page);
        let response = self.xhr(Request::get(url)).await?;
        let dto: SearchDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let result = dto.response;
        Ok(MangasPage {
            mangas: result
                .docs
                .iter()
                .filter_map(|doc| doc.to_manga(BASE_URL))
                .collect(),
            has_next_page: page.saturating_mul(PAGE_SIZE) < result.num_found.min(MAX_RESULTS),
        })
    }

    async fn bookreader_pages(
        &self,
        server: &str,
        identifier: &str,
        item_path: &str,
        path: &str,
    ) -> Result<Vec<Page>, SourceError> {
        let mut url = format!(
            "https://{server}/BookReader/BookReaderJSIA.php?id={}",
            encode_query(identifier)
        );
        let _formatted = write!(
            url,
            "&itemPath={}&server={}&format=json&subPrefix={}",
            encode_query(item_path),
            encode_query(server),
            encode_query(path)
        );
        let response = self.xhr(Request::get(url)).await?;
        let dto: BookReaderDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto
            .data
            .br_options
            .data
            .iter()
            .flatten()
            .enumerate()
            .map(|(index, page)| page_at(index, Some(page.uri.clone())))
            .collect())
    }

    async fn archive_pages(
        &self,
        server: &str,
        dir: &str,
        path: &str,
    ) -> Result<Vec<Page>, SourceError> {
        let archive_url = format!(
            "https://{server}/view_archive.php?archive={}",
            encode_query(&format!("{dir}/{path}"))
        );
        let response = self
            .net
            .send(Request::get(archive_url.clone()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let selector = parse_selector("table.archext tr > td:first-child > a[href]")?;
        Ok(doc
            .select(&selector)
            .map(|link| link.text().collect::<String>())
            .filter(|entry| {
                IMAGE_EXTENSIONS.contains(
                    &entry
                        .rsplit_once('.')
                        .map_or("", |(_, ext)| ext)
                        .to_lowercase()
                        .as_str(),
                )
            })
            .filter(|entry| !entry.contains("__MACOSX/"))
            .enumerate()
            .map(|(index, entry)| {
                page_at(
                    index,
                    Some(format!("{archive_url}&file={}", encode_query(&entry))),
                )
            })
            .collect())
    }
}

fn page_at(index: usize, image_url: Option<String>) -> Page {
    Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url,
        music_key: None,
    }
}

fn image_pages(item: &ItemDto, server: &str, dir: &str, path: &str) -> Vec<Page> {
    let mut files: Vec<&FileDto> = item
        .files
        .iter()
        .filter(|file| file.is_image() && file.folder() == path)
        .collect();
    files.sort_by_key(|file| crate::dto::natural_key(&file.name));
    files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let mut parts: Vec<String> = dir
                .trim_start_matches('/')
                .split('/')
                .map(encode_path_segment)
                .collect();
            parts.extend(file.name.split('/').map(encode_path_segment));
            page_at(index, Some(format!("https://{server}/{}", parts.join("/"))))
        })
        .collect()
}

fn chapter_url(chapter: &SChapter) -> String {
    if chapter.url.starts_with("http") {
        chapter.url.clone()
    } else {
        format!("{BASE_URL}{}", chapter.url)
    }
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/details/{}", manga.url)
}

fn search_terms(query: &str, filters: &[FilterChange]) -> Vec<String> {
    let mut terms = Vec::new();
    if !query.trim().is_empty() {
        terms.push(format!("({})", query.trim()));
    }
    if let Some(collection) = collection_value(filters) {
        terms.push(format!("collection:({collection})"));
    }
    for (position, field) in FIELDS {
        let value = filters
            .iter()
            .find(|change| change.position == *position)
            .and_then(|change| change.text_state.as_deref())
            .unwrap_or_default();
        if !value.trim().is_empty() {
            terms.push(format!("{field}:({})", value.trim()));
        }
    }
    terms.push("mediatype:(texts OR image)".to_owned());
    terms.push("NOT access-restricted-item:true".to_owned());
    terms
}

fn collection_value(filters: &[FilterChange]) -> Option<String> {
    let index = filters
        .iter()
        .find(|change| change.position == COLLECTION_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    COLLECTIONS
        .get(index)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

fn sort_parameter(filters: &[FilterChange], default_index: usize) -> String {
    let selection = filters
        .iter()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.sort_state);
    let index = selection
        .and_then(|selection| usize::try_from(selection.index).ok())
        .unwrap_or(default_index);
    let ascending = selection.is_some_and(|selection| selection.ascending);
    let field = SORTS.get(index).map_or_else(
        || SORTS.get(default_index).unwrap_or(&SORTS[0]).1,
        |(_, field)| *field,
    );
    format!("{field} {}", if ascending { "asc" } else { "desc" })
}

fn search_url(terms: &[String], sort: &str, page: i32) -> String {
    let mut url = format!(
        "{BASE_URL}/advancedsearch.php?q={}",
        encode_query(&terms.join(" AND "))
    );
    url.push_str("&fl%5B%5D=identifier&fl%5B%5D=title");
    let _formatted = write!(url, "&sort%5B%5D={}", encode_query(sort));
    let _formatted = write!(url, "&rows={PAGE_SIZE}&page={page}&output=json");
    url
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn decoded_path_segments(url: &str) -> Result<Vec<String>, SourceError> {
    let parsed = Url::parse(url)
        .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
    Ok(parsed
        .path()
        .split('/')
        .skip(1)
        .map(percent_decode)
        .collect())
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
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
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_encode(value: &str, safe: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for c in value.chars() {
        if safe(c) {
            out.push(c);
            continue;
        }
        let mut buffer = [0u8; 4];
        for byte in c.encode_utf8(&mut buffer).as_bytes() {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn encode_path_segment(value: &str) -> String {
    percent_encode(value, |c| {
        c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@[]".contains(c)
    })
}

fn encode_query(value: &str) -> String {
    percent_encode(value, |c| c.is_ascii_alphanumeric() || "-._~*+".contains(c))
}

fn filter_list() -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Collection".to_owned(),
            values: COLLECTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Sort {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: Some(ext_common::api::SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Separator {
            name: String::new(),
        },
    ];
    filters.extend(FIELD_NAMES.iter().map(|name| Filter::Text {
        name: (*name).to_owned(),
        default: String::new(),
    }));
    filters
}

#[async_trait]
impl Source for InternetArchive {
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
        self.search_page(page, "", &[], 0).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", &[], 2).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query, filters, 0).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let item = self.get_item(&manga.url).await?;
        if item.metadata.is_none() {
            return Err(SourceError::Other(REMOVED_ITEM.to_owned()));
        }
        manga = item.to_manga(manga, BASE_URL);
        manga.initialized = true;
        let chapters = item.to_chapters()?;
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
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let segments = decoded_path_segments(&chapter_url(chapter))?;
        let kind = segments.first().cloned().unwrap_or_default();
        let identifier = segments
            .get(1)
            .cloned()
            .ok_or_else(|| SourceError::Other("missing item identifier".to_owned()))?;
        let path = segments
            .iter()
            .skip(2)
            .cloned()
            .collect::<Vec<_>>()
            .join("/");
        let item = self.get_item(&identifier).await?;
        let server = item
            .server
            .clone()
            .ok_or_else(|| SourceError::Other(REMOVED_ITEM.to_owned()))?;
        let dir = item
            .dir
            .clone()
            .ok_or_else(|| SourceError::Other(REMOVED_ITEM.to_owned()))?;
        if kind == "details" {
            return self
                .bookreader_pages(&server, &identifier, &dir, &path)
                .await;
        }
        if item.files.iter().any(|file| file.name == path) {
            return self.archive_pages(&server, &dir, &path).await;
        }
        Ok(image_pages(&item, &server, &dir, &path))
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
        let url = self.image_url(page).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_terms_follow_the_recorded_order_and_defaults() {
        assert_eq!(
            search_terms("", &[]),
            vec![
                "collection:(comics)",
                "mediatype:(texts OR image)",
                "NOT access-restricted-item:true",
            ]
        );
    }

    #[test]
    fn search_terms_add_the_query_fields_and_collection() {
        let filters = vec![
            FilterChange {
                position: 0,
                select_state: Some(10),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                text_state: Some(" Miura ".to_owned()),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            search_terms(" love ", &filters),
            vec![
                "(love)",
                "creator:(Miura)",
                "mediatype:(texts OR image)",
                "NOT access-restricted-item:true",
            ]
        );
    }

    #[test]
    fn sort_parameter_defaults_and_honours_the_filter() {
        assert_eq!(sort_parameter(&[], 2), "addeddate desc");
        let filters = vec![FilterChange {
            position: 1,
            sort_state: Some(ext_common::api::SortSelection {
                index: 4,
                ascending: true,
            }),
            ..FilterChange::default()
        }];
        assert_eq!(sort_parameter(&filters, 0), "titleSorter asc");
    }

    #[test]
    fn search_url_encodes_like_the_recorded_requests() {
        let terms = vec!["collection:(comics)".to_owned()];
        assert_eq!(
            search_url(&terms, "week desc", 2),
            "https://archive.org/advancedsearch.php?q=collection%3A%28comics%29&fl%5B%5D=identifier&fl%5B%5D=title&sort%5B%5D=week%20desc&rows=50&page=2&output=json"
        );
    }

    #[test]
    fn path_segments_are_decoded_before_they_are_joined() {
        assert_eq!(
            decoded_path_segments("https://archive.org/details/manga_Berserk/Berserk%20Artbook")
                .unwrap(),
            vec!["details", "manga_Berserk", "Berserk Artbook"]
        );
        assert_eq!(percent_decode("a%2Fb%zz"), "a/b%zz");
    }
}
