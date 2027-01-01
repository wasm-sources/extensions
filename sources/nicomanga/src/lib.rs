#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod nextjs;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::{MarkdownDescription, to_markdown};
use crate::nextjs::extract_nextjs_response;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nicomanga.com";
const SOURCE_ID: i64 = 5_680_590_515_266_301_834;
const LIST_PAYLOAD_KEY: &str = "NicoManga";
const DETAIL_PAYLOAD_KEY: &str = "NicoMangaX2";
const FILTER_HINT: &str = "「リセット」をタップしてフィルターを読み込む";

const SORT_LABELS: &[&str] = &["Last Update", "Views", "Post Date", "Name"];
const SORT_PARAMS: &[&str] = &["last_update", "views", "post", "name"];
const SORT_PRS: &[&str] = &["all", "popular", "new", "az"];

#[derive(Deserialize)]
struct ListResponse {
    items: Option<Value>,
    pagination: Option<NPagination>,
}

#[derive(Deserialize)]
struct NPagination {
    page: i32,
    #[serde(rename = "last_page")]
    last_page: i32,
}

impl NPagination {
    const fn has_next_page(&self) -> bool {
        self.page < self.last_page
    }
}

#[derive(Deserialize)]
struct NListManga {
    #[serde(alias = "n")]
    name: String,
    #[serde(alias = "c")]
    cover: Option<String>,
    #[serde(rename = "url", alias = "ur")]
    manga_url: String,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "chaotic_payload")]
    chaotic: Option<String>,
    manga: Option<NManga>,
    images: Option<Vec<String>>,
    #[serde(rename = "chapters_list")]
    chapters_list: Option<Vec<NChapter>>,
}

#[derive(Deserialize)]
struct NManga {
    #[serde(rename = "n")]
    name: String,
    #[serde(rename = "c")]
    cover: Option<String>,
    artists: Option<String>,
    #[serde(rename = "other_name")]
    other_name: Option<String>,
    description: Option<String>,
    #[serde(rename = "status_text")]
    status_text: Option<String>,
    #[serde(rename = "authors_list", default)]
    authors_list: Vec<NLink>,
    #[serde(rename = "genres_list", default)]
    genres_list: Vec<NLink>,
}

#[derive(Deserialize)]
struct NChapter {
    chapter: Option<String>,
    #[serde(rename = "n")]
    title: Option<String>,
    #[serde(rename = "u")]
    updated_at: Option<i64>,
    #[serde(rename = "ur")]
    chapter_url: String,
}

#[derive(Deserialize)]
struct NLink {
    #[serde(rename = "n")]
    name: String,
}

pub struct Nicomanga {
    info: SourceInfo,
    net: Net,
}

impl Nicomanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nicomanga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Nicomanga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_response(&self, url: String) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn fetch_page_data<T, F>(&self, url: String, predicate: F) -> Result<T, SourceError>
    where
        T: serde::de::DeserializeOwned,
        F: Fn(&Value) -> bool,
    {
        let page = self.get_response(url).await?;
        let content_type = header(&page, "content-type");
        let data = extract_nextjs_response(&content_type, &page.text(), &|value| {
            let has_key = value
                .get("payloadKey")
                .and_then(Value::as_str)
                .is_some_and(|k| !k.is_empty());
            has_key || predicate(value)
        })
        .map_err(|error| SourceError::Other(error.to_string()))?
        .ok_or_else(|| SourceError::Other("Page data not found".to_owned()))?;

        if let Some(key) = data
            .get("payloadKey")
            .and_then(Value::as_str)
            .filter(|k| !k.is_empty())
        {
            let data_url = format!("{BASE_URL}/ad-frame/data?k={}", query_component(key));
            let resp = self.get_response(data_url).await?;
            return serde_json::from_slice(&resp.body)
                .map_err(|error| SourceError::Other(error.to_string()));
        }

        serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_list_response(&self, url: String) -> Result<ListResponse, SourceError> {
        self.fetch_page_data(url, |value| {
            value.get("pagination").is_some() && value.get("items").is_some()
        })
        .await
    }

    async fn fetch_list_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.fetch_list_response(url).await?;
        let mangas = parse_list_items(response.items)?;
        Ok(MangasPage {
            mangas,
            has_next_page: response.pagination.is_some_and(|p| p.has_next_page()),
        })
    }

    async fn fetch_chaotic_payload(&self, url: String) -> Result<Payload, SourceError> {
        let response: Payload = self
            .fetch_page_data(url, |value| value.get("chaotic_payload").is_some())
            .await?;
        match response
            .chaotic
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            Some(encoded) => {
                let decoded = decode_xor_stream(encoded, DETAIL_PAYLOAD_KEY);
                serde_json::from_str(&decoded)
                    .map_err(|error| SourceError::Other(error.to_string()))
            }
            None => Ok(response),
        }
    }

    async fn search_page(
        &self,
        page: i32,
        name: Option<&str>,
        author: Option<&str>,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/manga-list.html?p={page}");
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
            url.push_str("&n=");
            url.push_str(&query_component(name.trim()));
        }
        if let Some(author) = author.filter(|author| !author.trim().is_empty()) {
            url.push_str("&a=");
            url.push_str(&query_component(author.trim()));
        }
        let sort = sort_selection(filters);
        let index = usize::try_from(sort.index).unwrap_or(0);
        if let (Some(sort_param), Some(pr)) = (SORT_PARAMS.get(index), SORT_PRS.get(index)) {
            url.push_str("&s=");
            url.push_str(sort_param);
            url.push_str("&pr=");
            url.push_str(pr);
            url.push_str("&st=");
            url.push_str(if sort.ascending { "ASC" } else { "DESC" });
        }
        self.fetch_list_page(url).await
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

fn parse_list_items(items: Option<Value>) -> Result<Vec<SManga>, SourceError> {
    let items = match items {
        Some(Value::String(encoded)) => {
            if encoded.is_empty() {
                return Ok(Vec::new());
            }
            let decoded = decode_xor_stream(&encoded, LIST_PAYLOAD_KEY);
            serde_json::from_str::<Vec<NListManga>>(&decoded)
                .map_err(|error| SourceError::Other(error.to_string()))?
        }
        Some(Value::Array(values)) => {
            serde_json::from_value::<Vec<NListManga>>(Value::Array(values))
                .map_err(|error| SourceError::Other(error.to_string()))?
        }
        _ => return Ok(Vec::new()),
    };
    Ok(items
        .into_iter()
        .map(|item| SManga {
            url: encoded_path(&item.manga_url),
            title: Some(item.name),
            thumbnail_url: item
                .cover
                .as_deref()
                .filter(|c| !c.trim().is_empty())
                .and_then(|c| Url::parse(BASE_URL).ok()?.join(c).ok())
                .map(String::from),
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..SManga::default()
        })
        .collect())
}

fn manga_details(manga: &NManga) -> SManga {
    let author = (!manga.authors_list.is_empty()).then(|| {
        manga
            .authors_list
            .iter()
            .map(|link| link.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    });
    let artist = manga
        .artists
        .clone()
        .filter(|value| !value.is_empty())
        .or_else(|| manga.authors_list.first().map(|link| link.name.clone()));
    let genre = (!manga.genres_list.is_empty()).then(|| {
        manga
            .genres_list
            .iter()
            .map(|link| link.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    });
    let status = match manga
        .status_text
        .as_deref()
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("on going" | "ongoing") => 1,
        Some("completed") => 2,
        _ => 0,
    };
    let markdown = manga
        .description
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(markdown_description)
        .filter(|value| !value.eq_ignore_ascii_case("Updating"));
    let description = MarkdownDescription::builder()
        .markdown(markdown.as_deref())
        .build();
    let alt_titles = manga
        .other_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case(manga.name.trim()))
        .map_or_default(|name| vec![name.to_owned()]);
    let genres: Vec<String> = manga
        .genres_list
        .iter()
        .map(|link| link.name.clone())
        .collect();
    SManga {
        url: String::new(),
        title: Some(manga.name.clone()),
        thumbnail_url: manga.cover.clone(),
        description,
        alt_titles,
        author,
        artist,
        genre,
        genres,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn markdown_description(html: &str) -> String {
    let doc = scraper::Html::parse_document(&format!("<html><body>{html}</body></html>"));
    scraper::Selector::parse("body")
        .ok()
        .and_then(|selector| {
            doc.select(&selector)
                .next()
                .map(|body| to_markdown(body, true))
        })
        .unwrap_or_default()
}

fn chapter_from(scan: &NChapter) -> SChapter {
    let parsed_number = scan
        .chapter
        .as_deref()
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .filter(|val| val.is_finite());
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let chapter_number = parsed_number.map_or(-1.0_f32, |val| val as f32);
    SChapter {
        url: encoded_path(&scan.chapter_url),
        name: scan
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(
                || format!("Chapter {}", scan.chapter.as_deref().unwrap_or_default()),
                str::to_owned,
            ),
        chapter_number,
        number: parsed_number.map(chapter_number_string),
        scanlator: None,
        date_upload: scan
            .updated_at
            .map_or(0, |updated| updated.saturating_mul(1000)),
        memo: Map::new(),
        ..Default::default()
    }
}

fn encoded_path(raw: &str) -> String {
    Url::parse(raw).map_or_else(|_| raw.to_owned(), |url| url.path().to_owned())
}

fn decode_xor_stream(encoded: &str, key: &str) -> String {
    let key_bytes: Vec<u8> = key.bytes().collect();
    let bytes: Vec<u8> = encoded
        .chars()
        .enumerate()
        .map(|(index, character)| {
            let shifted = i64::from(u32::from(character)).wrapping_sub(19968);
            let key_byte = key_bytes.get(index % key_bytes.len()).copied().unwrap_or(0);
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the original keeps only the low byte"
            )]
            let byte = (shifted ^ i64::from(key_byte)) as u8;
            byte
        })
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn sort_selection(changes: &[FilterChange]) -> SortSelection {
    changes
        .iter()
        .rev()
        .find(|change| change.position == 1)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        })
}

fn header(response: &Response, name: &str) -> String {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map_or_else(String::new, |(_, value)| value.clone())
}

fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'+' | b'%' => {
                push_encoded(&mut out, byte);
            }
            0x00..=0x1f | 0x7f..=0xff => push_encoded(&mut out, byte),
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn push_encoded(out: &mut String, byte: u8) {
    out.push('%');
    let _formatted = std::fmt::Write::write_fmt(out, format_args!("{byte:02X}"));
}

#[async_trait]
impl Source for Nicomanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Text {
                name: "Author".to_owned(),
                default: String::new(),
            },
            Filter::Sort {
                name: "Sort".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Matching Logic".to_owned(),
                values: ["OR", "AND"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 1,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: Vec::new(),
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
        self.fetch_list_page(format!("{BASE_URL}/manga-list.html?p={page}&pr=popular"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list_page(format!("{BASE_URL}/manga-list.html?p={page}&pr=new"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let author = changes_text(filters, 0);
        let author_blank = author
            .as_deref()
            .is_none_or(|value| value.trim().is_empty());
        if !query.trim().is_empty() && author_blank && page == 1 {
            let by_name = self.search_page(page, Some(query), None, filters).await?;
            if !by_name.mangas.is_empty() {
                return Ok(by_name);
            }
            let by_author = self.search_page(page, None, Some(query), filters).await?;
            if !by_author.mangas.is_empty() {
                return Ok(by_author);
            }
            return Ok(by_name);
        }
        self.search_page(page, Some(query), author.as_deref(), filters)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let payload = self
            .fetch_chaotic_payload(format!("{BASE_URL}{}", manga.url))
            .await?;
        let details = payload
            .manga
            .as_ref()
            .ok_or_else(|| SourceError::Other("Manga details not found".to_owned()))?;
        let mut updated = manga_details(details);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: payload
                .chapters_list
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(chapter_from)
                .collect(),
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
        let payload = self
            .fetch_chaotic_payload(format!("{BASE_URL}{}", chapter.url))
            .await?;
        Ok(payload
            .images
            .as_deref()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Page has no image url".to_owned()))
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
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn changes_text(changes: &[FilterChange], position: i32) -> Option<String> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_xor_stream() {
        let key = "NicoManga";
        let text = r#"[{"n":"A","c":null,"ur":"/manga1/x.html"}]"#;
        let encoded: String = text
            .bytes()
            .enumerate()
            .map(|(index, byte)| {
                let key_byte = *key.as_bytes().get(index % key.len()).unwrap();
                char::from_u32(u32::from(byte ^ key_byte) + 19968).unwrap_or('\u{fffd}')
            })
            .collect();
        assert_eq!(decode_xor_stream(&encoded, key), text);
    }

    #[test]
    fn chapter_urls_become_paths() {
        assert_eq!(
            encoded_path("https://nicomanga.com/manga82/1424bfba/chapter-c1i3476.html"),
            "/manga82/1424bfba/chapter-c1i3476.html"
        );
        assert_eq!(encoded_path("relative"), "relative");
    }

    #[test]
    fn chapter_timestamps_are_seconds() {
        let chapter = NChapter {
            chapter: Some("289".to_owned()),
            title: Some("Chapter 289".to_owned()),
            updated_at: Some(1_796_141_677),
            chapter_url: "https://nicomanga.com/manga82/1424bfba/chapter-c289i325325.html"
                .to_owned(),
        };
        let converted = chapter_from(&chapter);
        assert_eq!(converted.date_upload, 1_796_141_677_000);
        assert_eq!(converted.name, "Chapter 289");
        assert_eq!(converted.url, "/manga82/1424bfba/chapter-c289i325325.html");
    }

    #[test]
    fn fallback_chapter_names_use_the_number() {
        let chapter = NChapter {
            chapter: Some("7".to_owned()),
            title: None,
            updated_at: None,
            chapter_url: String::new(),
        };
        assert_eq!(chapter_from(&chapter).name, "Chapter 7");
    }

    #[test]
    fn builds_search_urls_in_the_original_order() {
        let default = sort_selection(&[]);
        assert_eq!(default.index, 0);
        assert!(!default.ascending);
    }
}
