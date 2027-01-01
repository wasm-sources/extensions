#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod nextjs;

use std::sync::{Arc, Mutex};

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockModeDecrypt, KeyIvInit};
use aes::{Aes128, Aes192, Aes256};
use async_trait::async_trait;
use chrono::{Datelike, FixedOffset, NaiveDate, TimeZone, Utc, Weekday};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::CATEGORIES;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://flowercomics.jp";
const SOURCE_ID: i64 = 6_525_907_185_900_913_523;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const OVERALL_RANKING: &str = "総合";
const LOCK_ICON: &str = "🔒 ";

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RankingBlock {
    ranking_type_name: String,
    titles: Vec<Entries>,
}

#[derive(Deserialize)]
struct LatestData {
    weekdays: std::collections::HashMap<String, Vec<Entries>>,
}

#[derive(Clone, Deserialize)]
struct Entries {
    id: i64,
    thumbnail: Option<Thumbnail>,
    name: String,
}

#[derive(Clone, Deserialize)]
struct Thumbnail {
    src: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryChapters {
    #[serde(rename = "earlyChapters")]
    early: Vec<EpisodeEntry>,
    #[serde(rename = "omittedMiddleChapters")]
    omitted_middle: Vec<EpisodeEntry>,
    #[serde(rename = "latestChapters")]
    latest: Vec<EpisodeEntry>,
}

impl EntryChapters {
    fn chapters(&self) -> Vec<&EpisodeEntry> {
        self.early
            .iter()
            .chain(self.omitted_middle.iter())
            .chain(self.latest.iter())
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeEntry {
    chapter_type: i32,
    id: i64,
    sub_title: Option<String>,
    title: String,
    updated: Option<String>,
}

impl EpisodeEntry {
    fn is_locked(&self) -> bool {
        matches!(self.chapter_type, 2..=4)
    }
}

#[derive(Deserialize)]
struct PageEntry {
    src: String,
    crypto: Option<Crypto>,
}

#[derive(Deserialize)]
struct Crypto {
    iv: String,
    key: String,
}

pub struct Flowercomics {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_text(element, &mut out);
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "br"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            scraper::Node::Text(text) => {
                for character in text.text.chars() {
                    if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{0C}') {
                        if !out.is_empty() && !out.ends_with(' ') {
                            out.push(' ');
                        }
                    } else {
                        out.push(character);
                    }
                }
            }
            scraper::Node::Element(node) => {
                let block = is_block(node.name());
                if block && !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                if let Some(inner) = ElementRef::wrap(child) {
                    append_text(inner, out);
                }
            }
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
}

fn text_of(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(doc.select(&selector).next().map(jsoup_text))
}

fn all_texts(doc: &Html, css: &str) -> Result<Vec<String>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(doc.select(&selector).map(jsoup_text).collect())
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let value = element.attr(attribute)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok().map(|url| url.to_string())
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(raw, "%Y/%m/%d") else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(7 * 60 * 60) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| zone.from_local_datetime(&time).single())
        .map_or(0, |date| date.timestamp_millis())
}

fn weekday_key(now: i64) -> String {
    let date = Utc
        .timestamp_millis_opt(now)
        .single()
        .unwrap_or_else(Utc::now);
    let Some(zone) = FixedOffset::east_opt(9 * 60 * 60) else {
        return "mon".to_owned();
    };
    let day = date.with_timezone(&zone).weekday();
    let name = match day {
        Weekday::Mon => "mon",
        Weekday::Tue => "tue",
        Weekday::Wed => "wed",
        Weekday::Thu => "thu",
        Weekday::Fri => "fri",
        Weekday::Sat => "sat",
        Weekday::Sun => "sun",
    };
    name.to_owned()
}

impl Entries {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .and_then(|thumbnail| thumbnail.src.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl EpisodeEntry {
    fn to_schapter(&self) -> SChapter {
        let lock = if self.is_locked() { LOCK_ICON } else { "" };
        let sub_title = self.sub_title.clone().unwrap_or_else(|| "null".to_owned());
        SChapter {
            url: self.id.to_string(),
            name: format!("{lock}{}{sub_title}", self.title),
            date_upload: parse_date(self.updated.as_deref()),
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl Flowercomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Flower Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Flower Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
        }
    }

    fn hides_locked(&self) -> bool {
        match self.hide_locked.lock() {
            Ok(value) => *value,
            Err(_) => false,
        }
    }

    fn rsc_request(url: String) -> Request {
        Request::get(url).header("rsc", "1")
    }

    async fn fetch(&self, request: Request) -> Result<Response, SourceError> {
        self.net.send(request).await?.success()
    }

    async fn fetch_document(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.fetch(Request::get(url.to_owned())).await?;
        Ok(Html::parse_document(&String::from_utf8_lossy(
            &response.body,
        )))
    }

    fn extract<T: serde::de::DeserializeOwned>(
        response: &Response,
        predicate: impl Fn(&Value) -> bool,
    ) -> Result<Option<T>, SourceError> {
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        if content_type.contains("text/x-component") {
            let body = String::from_utf8_lossy(&response.body);
            Ok(nextjs::extract_from_rsc(&body, predicate))
        } else if content_type.contains("text/html") {
            let body = String::from_utf8_lossy(&response.body);
            Ok(nextjs::extract_from_html(&body, predicate))
        } else {
            Err(error(&format!(
                "Unsupported Content-Type for Next.js extraction: {content_type}"
            )))
        }
    }

    async fn get_update_day(&self, day: &str) -> Result<MangasPage, SourceError> {
        let response = self
            .fetch(Self::rsc_request(format!("{BASE_URL}/rensai")))
            .await?;
        let data: Option<LatestData> = Self::extract(&response, |value| {
            value.get("weekdays").is_some_and(Value::is_object)
        })?;
        let mangas = data
            .and_then(|data| data.weekdays.get(day).cloned())
            .unwrap_or_default()
            .iter()
            .map(Entries::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn parse_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let doc = self.fetch_document(url).await?;
        let base = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        let selector = parse_selector("div.grid > a[href^='/title/']")?;
        let title_selector = parse_selector("p.text-black")?;
        let image_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for link in doc.select(&selector) {
            let title = link
                .select(&title_selector)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| error("missing manga title"))?;
            let url = abs_url(&base, link, "href")
                .and_then(|href| Url::parse(&href).ok())
                .and_then(|url| {
                    url.path_segments()
                        .and_then(|mut segments| segments.next_back().map(str::to_owned))
                })
                .unwrap_or_default();
            mangas.push(SManga {
                url,
                title: Some(title),
                thumbnail_url: link
                    .select(&image_selector)
                    .next()
                    .and_then(|image| abs_url(&base, image, "src")),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn category(changes: &[FilterChange]) -> &'static (&'static str, &'static str, &'static str) {
        let index = changes
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        CATEGORIES.get(index).unwrap_or(&CATEGORIES[0])
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hides_locked()),
            default: false,
        }]
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/title/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/chapter/{}/viewer", chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .fetch(Request::get(url.to_owned()))
            .await?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Flowercomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Category".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(label, _, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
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
            && let PrefValue::Bool(hide) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hide;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .fetch(Self::rsc_request(format!("{BASE_URL}/ranking")))
            .await?;
        let data: Option<Vec<RankingBlock>> = Self::extract(&response, |value| {
            value.as_array().is_some_and(|items| {
                items.first().is_some_and(|first| {
                    first.get("rankingTypeName").is_some() && first.get("titles").is_some()
                })
            })
        })?;
        let mangas: Vec<SManga> = data
            .unwrap_or_default()
            .into_iter()
            .find(|block| block.ranking_type_name == OVERALL_RANKING)
            .map_or_default(|block| block.titles.iter().map(Entries::to_smanga).collect());
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let day = weekday_key((self.now)());
        self.get_update_day(&day).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            let (_, kind, value) = Self::category(filters);
            match *kind {
                "day" => return self.get_update_day(value).await,
                "rensai" => format!("{BASE_URL}/rensai/{value}"),
                _ => format!("{BASE_URL}/tag/{value}/{kind}"),
            }
        } else {
            format!("{BASE_URL}/search?keyword={}", encode_query(query))
        };
        self.parse_manga_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::manga_url(&manga);
        let response = self.fetch(Request::get(url.clone())).await?;
        let body = String::from_utf8_lossy(&response.body).into_owned();
        let doc = Html::parse_document(&body);
        let title = text_of(&doc, "h1")?.ok_or_else(|| error("missing manga title"))?;
        let author = all_texts(&doc, "a[href^='/author/'] p")?.join(", ");
        let description = text_of(&doc, "div.whitespace-pre-wrap p")?;
        let genre = all_texts(&doc, "ul[aria-label='ジャンルタグ一覧'] p")?.join(", ");
        let base = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        let thumbnail_url = {
            let selector = parse_selector("section img.object-cover")?;
            doc.select(&selector)
                .next()
                .and_then(|image| abs_url(&base, image, "src"))
        };
        let status_text = all_texts(&doc, "div.bg-main-blue p")?.join(" ");
        let status = if status_text.contains("完結") {
            2
        } else {
            i32::from(status_text.contains("更新予定") || status_text.contains("連載"))
        };
        let hide_locked = self.hides_locked();
        let chapters = nextjs::extract_from_html::<EntryChapters>(&body, |value| {
            value.get("earlyChapters").is_some()
                && value.get("omittedMiddleChapters").is_some()
                && value.get("latestChapters").is_some()
        })
        .map_or_default(|chapters| {
            chapters
                .chapters()
                .into_iter()
                .filter(|chapter| !hide_locked || !chapter.is_locked())
                .map(EpisodeEntry::to_schapter)
                .collect()
        });
        Ok(MangaUpdate {
            manga: SManga {
                title: Some(title),
                author: Some(author),
                description,
                genre: Some(genre),
                thumbnail_url,
                status,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: true,
                ..SManga::default()
            },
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
        let url = Self::chapter_url(chapter);
        let response = self.fetch(Self::rsc_request(url)).await?;
        let data: Option<Vec<PageEntry>> = Self::extract(&response, |value| {
            value.as_array().is_some_and(|items| {
                items
                    .first()
                    .is_some_and(|first| first.get("src").is_some())
            })
        })?;
        let data = data.ok_or_else(|| {
            error("Log in via WebView and rent or purchase this chapter to read.")
        })?;
        let mut pages = Vec::new();
        for entry in data.iter().filter(|entry| entry.crypto.is_some()) {
            let mut url = Url::parse(&entry.src)
                .map_err(|error| SourceError::Other(format!("image url: {error}")))?;
            if let Some(crypto) = &entry.crypto {
                url.set_fragment(Some(&format!("{}:{}", crypto.key, crypto.iv)));
            }
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(url.to_string()),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| error("missing image url"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let (target, fragment) = match url.split_once('#') {
            Some((target, fragment)) => (target.to_owned(), Some(fragment.to_owned())),
            None => (url, None),
        };
        let response = self.fetch(Request::get(target)).await?;
        if let Some(fragment) = fragment.filter(|fragment| fragment.contains(':'))
            && let Some((key, iv)) = fragment.split_once(':')
        {
            let mut fetched = response.into_fetched();
            fetched.body = decrypt(key, iv, &fetched.body)?;
            if let Some(tx) = progress {
                let _progress_sent = tx.send(100).await;
            }
            return Ok(fetched);
        }
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(response.into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn decode_hex(value: &str) -> Result<Vec<u8>, SourceError> {
    if !value.len().is_multiple_of(2) {
        return Err(error("Unexpected hex string"));
    }
    let mut out = Vec::with_capacity(value.len() / 2);
    let bytes = value.as_bytes();
    for pair in bytes.chunks(2) {
        let text =
            std::str::from_utf8(pair).map_err(|error| SourceError::Other(error.to_string()))?;
        let byte = u8::from_str_radix(text, 16)
            .map_err(|error| SourceError::Other(format!("hex: {error}")))?;
        out.push(byte);
    }
    Ok(out)
}

fn unpad<E>(result: Result<&[u8], E>) -> Result<Vec<u8>, SourceError> {
    result
        .map(<[u8]>::to_vec)
        .map_err(|_error| error("AES decrypt failed"))
}

fn decrypt(key: &str, iv: &str, body: &[u8]) -> Result<Vec<u8>, SourceError> {
    let key = decode_hex(key)?;
    let iv = decode_hex(iv)?;
    let invalid = || error("invalid AES key or IV");
    let iv: [u8; 16] = iv.as_slice().try_into().map_err(|_error| invalid())?;
    match key.len() {
        16 => {
            let key: [u8; 16] = key.as_slice().try_into().map_err(|_error| invalid())?;
            let mut out = body.to_vec();
            unpad(
                cbc::Decryptor::<Aes128>::new(&key.into(), &iv.into())
                    .decrypt_padded::<Pkcs7>(&mut out),
            )
        }
        24 => {
            let key: [u8; 24] = key.as_slice().try_into().map_err(|_error| invalid())?;
            let mut out = body.to_vec();
            unpad(
                cbc::Decryptor::<Aes192>::new(&key.into(), &iv.into())
                    .decrypt_padded::<Pkcs7>(&mut out),
            )
        }
        32 => {
            let key: [u8; 32] = key.as_slice().try_into().map_err(|_error| invalid())?;
            let mut out = body.to_vec();
            unpad(
                cbc::Decryptor::<Aes256>::new(&key.into(), &iv.into())
                    .decrypt_padded::<Pkcs7>(&mut out),
            )
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chapter_dates() {
        assert_eq!(parse_date(Some("2026/10/07")), 1_791_306_000_000);
        assert_eq!(parse_date(Some("")), 0);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("2026-10-07")), 0);
    }

    #[test]
    fn picks_the_weekday_key_in_tokyo() {
        assert_eq!(weekday_key(1_796_574_000_000), "mon");
        assert_eq!(weekday_key(1_796_660_400_000), "tue");
    }

    #[test]
    fn normalizes_only_ascii_whitespace() {
        let doc = Html::parse_document(
            "<p class='text-black'>\n  会長！！　そんなに\n 怒らないで！！ </p>",
        );
        let selector = parse_selector("p.text-black").unwrap();
        let text = jsoup_text(doc.select(&selector).next().unwrap());
        assert_eq!(text, "会長！！　そんなに 怒らないで！！");
    }

    #[test]
    fn decrypts_aes_cbc_with_pkcs7() {
        let ciphertext =
            decode_hex("c88053d4b24d8455c44b5fb06790db134b6926919a76a8bb0b15cf6766d267c0").unwrap();
        let plain = decrypt(
            "000102030405060708090a0b0c0d0e0f",
            "0f0e0d0c0b0a09080706050403020100",
            &ciphertext,
        )
        .unwrap();
        assert_eq!(plain, b"flower comics aes test");
    }

    #[test]
    fn rejects_invalid_keys() {
        assert!(decode_hex("abc").is_err());
        assert!(decrypt("00", "00", b"x").is_err());
    }
}
