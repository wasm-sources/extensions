#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Months};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://readrealm.co";
const API_URL: &str = "https://api.readrealm.co/reader/book";
const IMAGE_URL: &str = "https://image.readrealm.co";
const SOURCE_ID: i64 = 702_761_992_332_293_393;
const PAGE_SIZE: usize = 20;
const SECTION_SIZE: usize = 50;
const PREF_SHOW_PAID: &str = "show_paid_chapters";

const SORT_OPTIONS: &[(&str, &str)] = &[("ผู้เข้าชมสูงสุด", "popular"), ("อัปเดตล่าสุด", "update")];

const STATUS_OPTIONS: &[(&str, &str)] =
    &[("ทั้งหมด", ""), ("จบแล้ว", "ended"), ("ยังไม่จบ", "continue")];

const RATING_OPTIONS: &[(&str, &str)] =
    &[("ทั้งหมด", ""), ("ทั่วไป (PG)", "PG"), ("18+ ขึ้นไป (NC)", "NC")];

const CATEGORIES: &[&str] = &[
    "รักโรแมนติก",
    "ดราม่า",
    "ตลก,คอมเมดี้",
    "แฟนตาซี",
    "เกมออนไลน์",
    "กำลังภายใน",
    "แอคชั่น",
    "ผจญภัย",
    "อดีต,อนาคต",
    "โบราณ,ย้อนยุค",
    "ไซไฟ,วิทยาศาสตร์",
    "ระทึกขวัญ",
    "สืบสวน",
    "สะท้อนชีวิต",
    "แฟนฟิค (FanFiction)",
    "วาย (Yaoi)",
    "ยูริ (Yuri)",
    "ฮาเร็ม",
    "ต่างโลก",
    "ชีวิตในโรงเรียน",
    "เกิดใหม่",
    "ระบบ",
];

#[derive(Deserialize)]
struct Book {
    #[serde(rename = "book_ID")]
    id: String,
    #[serde(rename = "book_subject")]
    subject: String,
    #[serde(rename = "book_cover")]
    cover: Option<StoredFile>,
    #[serde(rename = "book_status")]
    ended: bool,
    #[serde(rename = "book_category")]
    category: Option<Category>,
    #[serde(rename = "book_tag", default)]
    tags: Vec<String>,
    #[serde(rename = "book_tags", default)]
    list_tags: Vec<String>,
    #[serde(rename = "book_writer")]
    writer: Option<Writer>,
    #[serde(rename = "book_details")]
    details: Option<String>,
    #[serde(rename = "book_synopsis")]
    synopsis: Option<String>,
    #[serde(rename = "book_rating")]
    rating: Option<String>,
    #[serde(rename = "book_chapter_count")]
    chapter_count: usize,
    #[serde(rename = "book_chapter_last_update")]
    last_update: Option<String>,
}

#[derive(Deserialize)]
struct StoredFile {
    #[serde(rename = "fileName")]
    file_name: String,
}

#[derive(Deserialize)]
struct Category {
    #[serde(rename = "category_main")]
    main: String,
    #[serde(rename = "category_secondary")]
    secondary: String,
}

#[derive(Deserialize)]
struct Writer {
    #[serde(rename = "profile_name")]
    profile_name: String,
}

#[derive(Deserialize)]
struct ChapterSection {
    data: Vec<ChapterRow>,
}

#[derive(Deserialize)]
struct ChapterRow {
    #[serde(rename = "book_chapter_ID")]
    id: String,
    #[serde(rename = "book_chapter_title")]
    title: String,
    #[serde(rename = "book_chapter_price")]
    price: String,
    #[serde(rename = "book_chapter_publish")]
    publish: Option<String>,
}

#[derive(Deserialize)]
struct ChapterData {
    chapter_content: Option<Vec<StoredFile>>,
}

pub struct ReadRealm {
    info: SourceInfo,
    net: Net,
    clock: Clock,
    show_paid: AtomicBool,
}

impl ReadRealm {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "ReadRealm".into(),
            lang: lang.into(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("ReadRealm ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.into()),
            home_url: Some(BASE_URL.into()),
        };
        Self {
            info,
            net,
            clock,
            show_paid: AtomicBool::new(false),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let resp = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&resp.text())
            .map_err(|err| SourceError::Other(format!("JSON parse error: {err}")))
    }

    async fn fetch_book(&self, id: &str) -> Result<Book, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/getBookHomePage"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut()
            .append_pair("book_type", "comic")
            .append_pair("book_id", id);
        self.get_json(url.as_str()).await
    }

    async fn get_chapters(&self, book: &Book) -> Result<Vec<SChapter>, SourceError> {
        let show_paid = self.show_paid.load(Ordering::Relaxed);
        let mut offsets: Vec<usize> = (0..book.chapter_count).step_by(SECTION_SIZE).collect();
        offsets.reverse();
        let mut rows = Vec::new();
        for offset in offsets {
            let mut url = Url::parse(&format!("{API_URL}/getListChaptersSectionPage"))
                .map_err(|err| SourceError::Other(err.to_string()))?;
            url.query_pairs_mut()
                .append_pair("book_type", "comic")
                .append_pair("book_id", &book.id)
                .append_pair("start_index", &(offset + 1).to_string())
                .append_pair("sort", "desc");
            let section: ChapterSection = self.get_json(url.as_str()).await?;
            rows.extend(section.data);
        }
        let now_ms = (self.clock)();
        let mut chapters = Vec::new();
        for (index, row) in rows.into_iter().enumerate() {
            if row.is_locked() && !show_paid {
                continue;
            }
            let last_update = if index == 0 {
                book.last_update.as_deref()
            } else {
                None
            };
            chapters.push(row.into_chapter(last_update, now_ms));
        }
        Ok(chapters)
    }

    async fn search_books(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        category: &str,
        status: &str,
        rating: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/getSearchBook"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        url.query_pairs_mut()
            .append_pair("searchText", query.trim())
            .append_pair("searchType", "comic")
            .append_pair("searchCategory", category)
            .append_pair("searchStatus", status)
            .append_pair("searchRating", rating)
            .append_pair("searchComicType", "")
            .append_pair("searchSort", sort)
            .append_pair("page", &page.to_string());
        let books: Vec<Book> = self.get_json(url.as_str()).await?;
        let has_next_page = books.len() == PAGE_SIZE;
        let mangas = books.into_iter().map(Book::into_manga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/comic/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/comic/chapter/{}", chapter.url)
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

impl Book {
    fn into_manga(self) -> SManga {
        let thumbnail_url = self
            .cover
            .map(|file| format!("{IMAGE_URL}/{}", file.file_name));
        let author = self.writer.map(|writer| writer.profile_name);
        let status = if self.ended { 2 } else { 1 };
        let genre = build_genre(self.category.as_ref(), &self.tags, &self.list_tags);
        let description = build_description(
            self.rating.as_deref(),
            self.synopsis.as_deref(),
            self.details.as_deref(),
        );
        SManga {
            url: self.id,
            title: Some(self.subject),
            artist: None,
            author,
            description,
            genre,
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl ChapterRow {
    fn is_locked(&self) -> bool {
        self.price.parse::<f64>().is_ok_and(|price| price > 0.0)
    }

    fn into_chapter(self, last_update: Option<&str>, now_ms: i64) -> SChapter {
        let name = if self.is_locked() {
            format!("🔒 {}", self.title)
        } else {
            self.title
        };
        let date_upload = match last_update {
            Some(ts) => parse_iso_date(ts),
            None => parse_relative_date(self.publish.as_deref(), now_ms),
        };
        SChapter {
            url: self.id,
            name,
            date_upload,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn build_genre(
    category: Option<&Category>,
    tags: &[String],
    list_tags: &[String],
) -> Option<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if let Some(cat) = category {
        for raw in [&cat.main, &cat.secondary] {
            if let Ok(idx) = raw.parse::<usize>()
                && let Some(&name) = CATEGORIES.get(idx)
                && seen.insert(name.to_owned())
            {
                out.push(name.to_owned());
            }
        }
    }
    for tag in tags.iter().chain(list_tags.iter()) {
        let clean = tag.strip_prefix('#').unwrap_or(tag).to_owned();
        if seen.insert(clean.clone()) {
            out.push(clean);
        }
    }
    (!out.is_empty()).then(|| out.join(", "))
}

fn rating_label(rating: Option<&str>) -> Option<&'static str> {
    match rating? {
        "PG" => Some("ทั่วไป (PG)"),
        "NC" => Some("18+ ขึ้นไป (NC)"),
        _ => None,
    }
}

fn html_to_markdown(html: &str) -> String {
    let fragment = Html::parse_fragment(html);
    let mut blocks = Vec::new();
    collect_blocks(fragment.root_element(), &mut blocks);
    blocks.join("\n\n").trim().to_owned()
}

fn collect_blocks(elem: ElementRef<'_>, blocks: &mut Vec<String>) {
    let mut inline = String::new();
    for child in elem.children() {
        match child.value() {
            Node::Text(text) => inline.push_str(text),
            Node::Element(el) => {
                let Some(child_ref) = ElementRef::wrap(child) else {
                    continue;
                };
                match el.name() {
                    "p" | "div" | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        flush_inline(&mut inline, blocks);
                        collect_blocks(child_ref, blocks);
                    }
                    "br" => inline.push('\n'),
                    _ => {
                        let text: String = child_ref.text().collect();
                        inline.push_str(&text);
                    }
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    flush_inline(&mut inline, blocks);
}

fn flush_inline(inline: &mut String, blocks: &mut Vec<String>) {
    let trimmed = inline.trim();
    if !trimmed.is_empty() {
        blocks.push(trimmed.to_owned());
    }
    inline.clear();
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_line_start = true;
    for ch in text.chars() {
        match ch {
            '*' | '[' | ']' | '_' | '~' | '`' | '\\' => {
                out.push('\\');
                out.push(ch);
                at_line_start = false;
            }
            '-' | '#' | '>' | '+' if at_line_start => {
                out.push('\\');
                out.push(ch);
                at_line_start = false;
            }
            '\n' => {
                out.push(ch);
                at_line_start = true;
            }
            _ => {
                out.push(ch);
                if ch != ' ' && ch != '\t' && ch != '\r' {
                    at_line_start = false;
                }
            }
        }
    }
    out
}

fn build_description(
    rating: Option<&str>,
    synopsis: Option<&str>,
    details: Option<&str>,
) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(label) = rating_label(rating) {
        parts.push(label.to_owned());
    }
    let details_text = details.map(|html| {
        let frag = Html::parse_fragment(html);
        frag.root_element().text().collect::<String>()
    });
    if let Some(syn) = synopsis {
        let trimmed = syn.trim();
        let duplicated = details_text
            .as_deref()
            .is_some_and(|text| text.contains(trimmed));
        if !trimmed.is_empty() && !duplicated {
            parts.push(escape_markdown(trimmed));
        }
    }
    if let Some(html) = details {
        let md = html_to_markdown(html);
        if !md.is_empty() {
            parts.push(escape_markdown(&md));
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn parse_iso_date(text: &str) -> i64 {
    DateTime::parse_from_rfc3339(text).map_or(0, |dt| dt.timestamp_millis())
}

fn parse_relative_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Ok(re) = Regex::new(r"(\d+)\s*(วินาที|นาที|ชั่วโมง|วัน|สัปดาห์|เดือน|ปี)ที่แล้ว")
    else {
        return 0;
    };
    let Some(caps) = re.captures(text) else {
        return 0;
    };
    let Ok(amount) = caps[1].parse::<i64>() else {
        return 0;
    };
    let Some(now) = DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let result = match &caps[2] {
        "วินาที" => Some(now - Duration::seconds(amount)),
        "นาที" => Some(now - Duration::minutes(amount)),
        "ชั่วโมง" => Some(now - Duration::hours(amount)),
        "วัน" => Some(now - Duration::days(amount)),
        "สัปดาห์" => Some(now - Duration::weeks(amount)),
        "เดือน" => u32::try_from(amount)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m))),
        _ => u32::try_from(amount)
            .ok()
            .and_then(|y| y.checked_mul(12))
            .and_then(|m| now.checked_sub_months(Months::new(m))),
    };
    result.map_or(0, |dt| dt.timestamp_millis())
}

fn extract_chapter_data(html: &str) -> Option<ChapterData> {
    let re = Regex::new(r#"self\.__next_f\.push\(\[\s*1\s*,\s*("(?:[^"\\]|\\.)*")\s*\]\)"#).ok()?;
    let mut payload = String::new();
    for caps in re.captures_iter(html) {
        if let Ok(chunk) = serde_json::from_str::<String>(&caps[1]) {
            payload.push_str(&chunk);
        }
    }
    let needle = "\"chapter_content\"";
    let pos = payload.find(needle)?;
    let bytes = payload.as_bytes();
    let mut start = pos;
    let mut depth = 0i32;
    while start > 0 {
        start -= 1;
        match *bytes.get(start)? {
            b'}' => depth += 1,
            b'{' => {
                if depth == 0 {
                    if let Some(val) = parse_json_prefix(&payload[start..])
                        && let Some(obj) = val.as_object()
                        && obj.contains_key("content_details")
                        && obj.contains_key("chapter_content")
                        && let Ok(data) = serde_json::from_value::<ChapterData>(val)
                    {
                        return Some(data);
                    }
                } else {
                    depth -= 1;
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_json_prefix(slice: &str) -> Option<Value> {
    let mut stream = serde_json::Deserializer::from_str(slice).into_iter::<Value>();
    stream.next()?.ok()
}

fn select_index(filters: &[FilterChange], position: i32, default: usize) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| usize::try_from(change.select_state?).ok())
        .unwrap_or(default)
}

#[async_trait]
impl Source for ReadRealm {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut categories = vec!["ทุกหมวด".to_owned()];
        categories.extend(CATEGORIES.iter().map(|&name| name.to_owned()));
        Ok(vec![
            Filter::Select {
                name: "เรียงตาม".into(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).into())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "หมวดหมู่".into(),
                values: categories,
                default: 0,
            },
            Filter::Select {
                name: "สถานะ".into(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).into())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "เรตติ้ง".into(),
                values: RATING_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).into())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_PAID.into()),
            title: Some("แสดงตอนที่ต้องใช้เหรียญ".into()),
            summary: Some("แสดงตอนที่ขายด้วย ReadCoin พร้อมเครื่องหมาย 🔒 ตอนเหล่านี้อ่านในแอปไม่ได้".into()),
            visible: true,
            enabled: true,
            current_value: Some(self.show_paid.load(Ordering::Relaxed)),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(flag) = value
        {
            self.show_paid.store(flag, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_books(page, "", "popular", "", "", "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_books(page, "", "update", "", "", "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort_idx = select_index(filters, 0, 0);
        let sort = SORT_OPTIONS
            .get(sort_idx)
            .map_or("popular", |(_, val)| *val);
        let cat_idx = select_index(filters, 1, 0);
        let category = if cat_idx == 0 {
            String::new()
        } else {
            (cat_idx - 1).to_string()
        };
        let status_idx = select_index(filters, 2, 0);
        let status = STATUS_OPTIONS.get(status_idx).map_or("", |(_, val)| *val);
        let rating_idx = select_index(filters, 3, 0);
        let rating = RATING_OPTIONS.get(rating_idx).map_or("", |(_, val)| *val);
        self.search_books(page, query, sort, &category, status, rating)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let book = self.fetch_book(&manga.url).await?;
        let chapters = if fetch_chapters {
            self.get_chapters(&book).await?
        } else {
            chapters
        };
        let mut updated = book.into_manga();
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url(chapter);
        let resp = self.net.send(Request::get(&url)).await?.success()?;
        let data = extract_chapter_data(&resp.text())
            .ok_or_else(|| SourceError::Other("Chapter data not found".into()))?;
        let Some(content) = data.chapter_content else {
            return Ok(Vec::new());
        };
        Ok(content
            .into_iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(format!("{IMAGE_URL}/{}", file.file_name)),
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
