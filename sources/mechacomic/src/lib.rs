#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use aes::Aes256;
use async_trait::async_trait;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mechacomic.jp";
const SOURCE_ID: i64 = 4_109_851_891_728_963_895;
const NAME: &str = "Mecha Comic";
const API_URL: &str = "https://mechacomic.jp/api/v1";
const RECOMMEND_API_URL: &str = "https://api.one.mechacomic.jp/v1/recommendation";
const CDN_URL: &str = "https://c.mechacomic.jp";
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36";

const GENRES: &[(&str, &str)] = &[
    ("ジャンル未選択", ""),
    ("少女漫画", "2"),
    ("女性漫画", "4"),
    ("少年漫画", "1"),
    ("青年漫画", "3"),
    ("ハーレクイン漫画", "36"),
    ("TL漫画", "6"),
    ("BL漫画", "24"),
    ("オトナコミック", "5"),
    ("レディースコミック", "34"),
];

const SORTS: &[(&str, &str)] = &[
    ("おすすめ順", ""),
    ("人気順", "current_rank"),
    ("新着順", "new_book"),
    ("レビュー評価が高い順", "review_score"),
    ("レビュー数が多い順", "review_count"),
    ("話数が多い順", "number_desc"),
    ("話数が少ない順", "number_asc"),
    ("続話・新刊入荷順", "new_chapter"),
    ("50音順", "syllabary"),
];

#[derive(Deserialize)]
struct RankingResponse {
    pagination: Pagination,
    ranking_books: Vec<RankingBook>,
}

#[derive(Deserialize)]
struct Pagination {
    current_page: i32,
    per_page: i32,
    total_entries: i32,
}

impl Pagination {
    fn has_next_page(&self) -> bool {
        self.current_page * self.per_page < self.total_entries
    }
}

#[derive(Deserialize)]
struct RankingBook {
    id: i64,
    name: String,
    jacket_image_path: Option<String>,
}

impl RankingBook {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .jacket_image_path
                .as_ref()
                .map(|path| format!("{CDN_URL}/images/{path}")),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct RecentResponse {
    books: Vec<RecentBook>,
    has_next_page: bool,
}

#[derive(Deserialize)]
struct RecentBook {
    id: i64,
    title: String,
    jacket_image_url: Option<String>,
}

impl RecentBook {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .jacket_image_url
                .as_ref()
                .map(|path| format!("{CDN_URL}/{path}")),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct CryptoKey {
    cryptokey: String,
}

#[derive(Deserialize)]
struct ContentData {
    pages: Vec<ContentPage>,
    images: HashMap<String, Vec<ImageData>>,
}

#[derive(Deserialize)]
struct ContentPage {
    image: Option<String>,
}

#[derive(Deserialize)]
struct ImageData {
    src: String,
}

impl ContentData {
    fn image_paths(&self) -> Vec<String> {
        self.pages
            .iter()
            .filter_map(|page| {
                let image = page.image.as_ref()?;
                self.images.get(image)?.first().map(|data| data.src.clone())
            })
            .collect()
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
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
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return String::new();
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_attr(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map_or_else(String::new, |raw| resolve_url(base, raw))
}

fn encoded_path(url: &str) -> Option<String> {
    Url::parse(url).ok().map(|url| url.path().to_owned())
}

fn decode_hex(input: &str) -> Result<Vec<u8>, SourceError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(SourceError::Other(format!(
            "unexpected hex string: {input}"
        )));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for [high, low] in bytes.as_chunks::<2>().0 {
        out.push((hex_nibble(*high)? << 4) | hex_nibble(*low)?);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, SourceError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(SourceError::Other(format!(
            "unexpected hex digit: {}",
            char::from(byte)
        ))),
    }
}

fn decrypt_image(key_hex: &str, body: &[u8]) -> Result<Vec<u8>, SourceError> {
    let key = decode_hex(key_hex)?;
    if body.len() < 16 {
        return Err(SourceError::Other("image body is too short".to_owned()));
    }
    let (iv, encrypted) = body.split_at(16);
    let mut buffer = encrypted.to_vec();
    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&key, iv)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    cipher
        .decrypt_padded::<Pkcs7>(&mut buffer)
        .map(<[u8]>::to_vec)
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn chapter_number(value: &str) -> f32 {
    value
        .strip_suffix('話')
        .unwrap_or(value)
        .parse::<f32>()
        .unwrap_or(-1.0)
}

fn parse_search(response: &Response) -> Result<MangasPage, SourceError> {
    let base = Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    let document = Html::parse_document(&response.text());
    let item = selector("li.p-bookList_item")?;
    let link = selector("dt.p-book_title a")?;
    let jacket = selector(r#"div.p-book_jacket img[class^="jacket_image"]"#)?;
    let mut mangas = Vec::new();
    for element in document.select(&item) {
        let link = element
            .select(&link)
            .next()
            .ok_or_else(|| SourceError::Other("Manga linki bulunamadı".to_owned()))?;
        let href = abs_attr(&base, link, "href");
        let path = encoded_path(&href).unwrap_or_default();
        let id = path.rsplit('/').next().unwrap_or_default().to_owned();
        mangas.push(SManga {
            url: id,
            title: Some(jsoup_text(link)),
            thumbnail_url: element
                .select(&jacket)
                .next()
                .map(|image| abs_attr(&base, image, "src"))
                .filter(|url| !url.is_empty()),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&selector("a.next_page")?).next().is_some(),
    })
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector(".p-bookInfo_title h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Manga başlığı bulunamadı".to_owned()))?;
    let mut manga = SManga {
        title: Some(title),
        thumbnail_url: document
            .select(&selector(".p-bookInfo_jacket img")?)
            .next()
            .map(|image| abs_attr(base, image, "src"))
            .filter(|url| !url.is_empty()),
        status: if document
            .select(&selector(".p-bookInfo .c-tag-completed")?)
            .next()
            .is_some()
        {
            2
        } else {
            1
        },
        ..SManga::default()
    };
    manga.author = Some(def_list_values(document, "作家")?.join(", "));
    manga.genre = Some(
        def_list_values(document, "ジャンル")?
            .into_iter()
            .chain(def_list_values(document, "タグ")?)
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.description = document
        .select(&selector(".p-bookInfo_summary p")?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    Ok(manga)
}

fn def_list_values(document: &Html, label: &str) -> Result<Vec<String>, SourceError> {
    let terms = selector("#js-anchor-defList dt")?;
    let items = selector(".p-sepList_item")?;
    let links = selector("a")?;
    let mut values = Vec::new();
    for term in document.select(&terms) {
        if !jsoup_text(term).contains(label) {
            continue;
        }
        let Some(definition) = next_element_sibling(term) else {
            continue;
        };
        if items_name_is_links(&definition, &items) {
            values.extend(definition.select(&items).map(jsoup_text));
        } else {
            values.extend(definition.select(&links).map(jsoup_text));
        }
    }
    Ok(values)
}

fn next_element_sibling(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element.next_siblings().find_map(ElementRef::wrap)
}

fn items_name_is_links(definition: &ElementRef<'_>, items: &Selector) -> bool {
    definition.select(items).next().is_some()
}

fn parse_chapters(document: &Html, hide_locked: bool) -> Result<Vec<SChapter>, SourceError> {
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let item = selector("ol.p-chapterList li.p-chapterList_item")?;
    let text_area = selector("dl.p-chapterList_txtArea")?;
    let download = selector(r#"a.p-btn-chapter[href*="download"]"#)?;
    let readable = selector(r#"a.p-btn-chapter[class*="c-btn-read"]"#)?;
    let number = selector("dt.p-chapterList_no")?;
    let name_sel = selector("dd.p-chapterList_name")?;
    let id = selector(r#"input[name="chapter_ids[]"]"#)?;
    let mut chapters = Vec::new();
    for element in document.select(&item) {
        if element.select(&text_area).next().is_none() {
            continue;
        }
        let download_path = element
            .select(&download)
            .next()
            .map(|link| abs_attr(&base, link, "href"))
            .and_then(|url| encoded_path(&url));
        let is_readable = download_path.is_some() || element.select(&readable).next().is_some();
        if hide_locked && !is_readable {
            continue;
        }
        let id = element
            .select(&id)
            .next()
            .and_then(|input| input.attr("value"))
            .ok_or_else(|| SourceError::Other("Bölüm kimliği bulunamadı".to_owned()))?;
        let name = element
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Bölüm adı bulunamadı".to_owned()))?;
        let mut memo = Map::new();
        if let Some(path) = &download_path {
            memo.insert("download".to_owned(), Value::String(path.clone()));
        }
        chapters.push(SChapter {
            url: id.to_owned(),
            name: if is_readable {
                name
            } else {
                format!("🔒 {name}")
            },
            chapter_number: element
                .select(&number)
                .next()
                .map_or(-1.0, |element| chapter_number(&own_text(element))),
            memo,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_volumes(
    document: &Html,
    book_id: &str,
    hide_locked: bool,
) -> Result<Vec<SChapter>, SourceError> {
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let item = selector("ol.p-volumeList li.p-volumeList_item")?;
    let body = selector("dl.p-volumeInfo_body")?;
    let link = selector("dt.p-volumeList_no a")?;
    let buttons = selector(r#"a.p-btn-volume[href*="download"]"#)?;
    let mut volumes = Vec::new();
    for element in document.select(&item) {
        if element.select(&body).next().is_none() {
            continue;
        }
        let link = element
            .select(&link)
            .next()
            .ok_or_else(|| SourceError::Other("Cilt bağlantısı bulunamadı".to_owned()))?;
        let href = abs_attr(&base, link, "href");
        let download_paths: Vec<String> = element
            .select(&buttons)
            .map(|button| abs_attr(&base, button, "href"))
            .filter_map(|url| encoded_path(&url))
            .collect();
        let full_path = download_paths
            .iter()
            .find(|path| !path.ends_with("/sample_download"))
            .cloned();
        if hide_locked && full_path.is_none() {
            continue;
        }
        let download_path = full_path
            .clone()
            .or_else(|| download_paths.first().cloned());
        let lock = match (&full_path, &download_path) {
            (Some(_), _) => "",
            (None, Some(_)) => "🔒 (Preview) ",
            (None, None) => "🔒 ",
        };
        let mut memo = Map::new();
        memo.insert("bookId".to_owned(), Value::String(book_id.to_owned()));
        if let Some(path) = &download_path {
            memo.insert("download".to_owned(), Value::String(path.clone()));
        }
        volumes.push(SChapter {
            url: encoded_path(&href)
                .unwrap_or_default()
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned(),
            name: format!("{lock}{}", jsoup_text(link)),
            memo,
            ..SChapter::default()
        });
    }
    Ok(volumes)
}

fn header(response: &Response, name: &str) -> Option<String> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

fn json<T: serde::de::DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_str(&response.text()).map_err(|error| SourceError::Other(error.to_string()))
}

pub struct Mechacomic {
    info: SourceInfo,
    net: Net,
    hide_locked: std::sync::Mutex<bool>,
}

impl Mechacomic {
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
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: std::sync::Mutex::new(false),
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/books/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        if let Some(download) = chapter.memo.get("download").and_then(Value::as_str) {
            return format!("{BASE_URL}{download}");
        }
        if let Some(book_id) = chapter.memo.get("bookId").and_then(Value::as_str) {
            return format!("{BASE_URL}/books/{book_id}/volume/{}/download", chapter.url);
        }
        format!("{BASE_URL}/chapters/{}/download", chapter.url)
    }

    fn is_hidden_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn desktop_request(url: &str) -> Request {
        Request::get(url)
            .header("User-Agent", DESKTOP_USER_AGENT)
            .header("Cookie", "_taste=all; _confirmed_adult=1")
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Self::desktop_request(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_book_page(&self, url: &str, page: i32) -> Result<Html, SourceError> {
        let mut parsed =
            Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        parsed
            .query_pairs_mut()
            .append_pair("page", &page.to_string());
        let response = self
            .net
            .send(Self::desktop_request(parsed.as_str()))
            .await?
            .success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.is_hidden_locked();
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    fn chapter_layout(
        &self,
        manga: &SManga,
        document: &Html,
        base: &Url,
    ) -> Result<ChapterLayout, SourceError> {
        let hide_locked = self.is_hidden_locked();
        let volumes_url = document
            .select(&selector(r#"a.c-nav_link[href$="/volumes"]"#)?)
            .next()
            .map(|link| abs_attr(base, link, "href"));
        let has_next_page = document.select(&selector("a.next_page")?).next().is_some();
        Ok(ChapterLayout {
            volumes_url,
            first_chapters: parse_chapters(document, hide_locked)?,
            first_volumes: parse_volumes(document, &manga.url, hide_locked)?,
            has_next_page,
        })
    }

    async fn chapters_of(
        &self,
        manga: &SManga,
        layout: ChapterLayout,
    ) -> Result<Vec<SChapter>, SourceError> {
        let hide_locked = self.is_hidden_locked();
        let mut chapters: Vec<SChapter> = Vec::new();
        if let Some(volumes_url) = layout.volumes_url {
            let mut page = 1;
            loop {
                let document = self.get_book_page(&volumes_url, page).await?;
                chapters.extend(parse_volumes(&document, &manga.url, hide_locked)?);
                if document.select(&selector("a.next_page")?).next().is_none() {
                    break;
                }
                page += 1;
            }
        }
        chapters.extend(layout.first_chapters);
        chapters.extend(layout.first_volumes);
        let mut page = 1;
        let mut has_next_page = layout.has_next_page;
        while has_next_page {
            page += 1;
            let document = self.get_book_page(&Self::manga_url(manga), page).await?;
            chapters.extend(parse_chapters(&document, hide_locked)?);
            chapters.extend(parse_volumes(&document, &manga.url, hide_locked)?);
            has_next_page = document.select(&selector("a.next_page")?).next().is_some();
        }
        chapters.reverse();
        Ok(chapters)
    }
}

struct ChapterLayout {
    volumes_url: Option<String>,
    first_chapters: Vec<SChapter>,
    first_volumes: Vec<SChapter>,
    has_next_page: bool,
}

#[async_trait]
impl Source for Mechacomic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Novels are not supported!".to_owned(),
            },
            Filter::Select {
                name: "ジャンル".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "並び替え".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::CheckBox {
                name: "完結のみ".to_owned(),
                default: false,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/sales_rankings/current"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let result: RankingResponse = json(&response)?;
        Ok(MangasPage {
            mangas: result
                .ranking_books
                .iter()
                .map(RankingBook::to_smanga)
                .collect(),
            has_next_page: result.pagination.has_next_page(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{RECOMMEND_API_URL}/recent"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("gender", "all");
            pairs.append_pair("is_adult", "true");
            pairs.append_pair("service_name", "web");
            pairs.append_pair("arrival_type", "new_title");
            pairs.append_pair("content_format", "all");
            pairs.append_pair("sort", "newest");
            pairs.append_pair("page", &page.to_string());
        }
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let result: RecentResponse = json(&response)?;
        Ok(MangasPage {
            mangas: result.books.iter().map(RecentBook::to_smanga).collect(),
            has_next_page: result.has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let selected = |position: i32, options: &[(&str, &str)]| {
            let index = filters
                .iter()
                .find(|change| change.position == position)
                .and_then(|change| change.select_state)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0);
            options
                .get(index)
                .map_or_else(String::new, |(_, value)| (*value).to_owned())
        };
        let genre = selected(1, GENRES);
        let sort = selected(2, SORTS);
        let completed = filters
            .iter()
            .any(|change| change.position == 3 && change.check_box_state == Some(true));
        let mut url = Url::parse(&format!("{BASE_URL}/books"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("text", query);
            }
            if !genre.is_empty() {
                pairs.append_pair("genre", &genre);
            }
            if !sort.is_empty() {
                pairs.append_pair("sort", &sort);
            }
            if completed {
                pairs.append_pair("filter[]", "completed");
            }
        }
        let response = self
            .net
            .send(Self::desktop_request(url.as_str()))
            .await?
            .success()?;
        parse_search(&response)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut details, layout) = {
            let (document, base) = self.get_document(&Self::manga_url(&manga)).await?;
            let details = parse_details(&document, &base)?;
            let layout = self.chapter_layout(&manga, &document, &base)?;
            (details, layout)
        };
        details.initialized = true;
        let chapters = self.chapters_of(&manga, layout).await?;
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?;
        let location = header(&response, "location");
        let viewer = location
            .and_then(|location| Url::parse(&location).ok())
            .ok_or_else(|| {
                SourceError::Other(
                    "Log in via WebView and purchase this product to read.".to_owned(),
                )
            })?;
        let contents_url = ["contents_vertical", "contents", "contents_page"]
            .into_iter()
            .find_map(|key| {
                viewer
                    .query_pairs()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value.into_owned())
            })
            .ok_or_else(|| {
                SourceError::Other(
                    "Log in via WebView and purchase this product to read.".to_owned(),
                )
            })?;
        let directory = viewer
            .query_pairs()
            .find(|(name, _)| name == "directory")
            .map_or_default(|(_, value)| value.into_owned());
        let manifest_path = viewer
            .query_pairs()
            .find(|(name, _)| name == "manifest_url")
            .map_or_default(|(_, value)| value.into_owned());
        let ver = viewer
            .query_pairs()
            .find(|(name, _)| name == "ver")
            .map(|(_, value)| value.into_owned());
        let mut contents_request = Url::parse(&contents_url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        match ver {
            Some(ver) => {
                contents_request.query_pairs_mut().append_pair("ver", &ver);
            }
            None => {
                contents_request.query_pairs_mut().append_key_only("ver");
            }
        }
        let contents = self
            .net
            .send(Request::get(contents_request.to_string()))
            .await?
            .success()?;
        let content_data: ContentData = json(&contents)?;
        let manifest = self
            .net
            .send(Request::get(format!("{BASE_URL}{manifest_path}")))
            .await?
            .success()?;
        let crypto_key: CryptoKey = json(&manifest)?;
        Ok(content_data
            .image_paths()
            .into_iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{directory}{path}#key={}", crypto_key.cryptokey)),
                music_key: None,
            })
            .collect())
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
        let response = self.net.send(Request::get(&url)).await?;
        let fragment = url
            .split('#')
            .nth(1)
            .filter(|fragment| fragment.starts_with("key="));
        let fetched = match fragment {
            Some(fragment) if (200..300).contains(&response.code) => {
                let key = fragment.strip_prefix("key=").unwrap_or_default();
                let body = decrypt_image(key, &response.body)?;
                Fetched {
                    content_type: header(&response, "content-type")
                        .unwrap_or_else(|| "image/jpeg".to_owned()),
                    body,
                }
            }
            _ => response.into_fetched(),
        };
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
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn hex_keys_decode_two_digits_at_a_time() {
        assert_eq!(decode_hex("00ff10").expect("valid hex"), vec![0, 255, 16]);
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
    }

    #[test]
    fn images_decrypt_with_the_prepended_iv() {
        use cbc::cipher::BlockModeEncrypt;

        let key = [7_u8; 32];
        let iv = [3_u8; 16];
        let plaintext = b"a decrypted image body";
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).expect("key and iv");
        let mut buffer = vec![0_u8; plaintext.len() + 16];
        buffer
            .get_mut(..plaintext.len())
            .unwrap()
            .copy_from_slice(plaintext);
        let encrypted = cipher
            .encrypt_padded::<Pkcs7>(&mut buffer, plaintext.len())
            .expect("padded");
        let mut body = iv.to_vec();
        body.extend_from_slice(encrypted);
        let key_hex = key.iter().fold(String::new(), |mut hex, byte| {
            let _formatted = write!(hex, "{byte:02x}");
            hex
        });
        assert_eq!(decrypt_image(&key_hex, &body).expect("decrypts"), plaintext);
    }

    #[test]
    fn chapter_numbers_drop_the_counter_suffix() {
        assert_eq!(chapter_number("078話"), 78.0);
        assert_eq!(chapter_number("001話"), 1.0);
        assert_eq!(chapter_number("番外編"), -1.0);
    }

    #[test]
    fn chapter_urls_prefer_the_download_memo() {
        let mut chapter = SChapter {
            url: "4177733".to_owned(),
            ..SChapter::default()
        };
        chapter.memo.insert(
            "download".to_owned(),
            Value::String("/books/1/volume/2/download".to_owned()),
        );
        assert_eq!(
            Mechacomic::chapter_url(&chapter),
            "https://mechacomic.jp/books/1/volume/2/download"
        );
        chapter.memo.clear();
        chapter
            .memo
            .insert("bookId".to_owned(), Value::String("184671".to_owned()));
        assert_eq!(
            Mechacomic::chapter_url(&chapter),
            "https://mechacomic.jp/books/184671/volume/4177733/download"
        );
    }
}
