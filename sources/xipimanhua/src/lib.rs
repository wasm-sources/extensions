#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://m.hipmh.com";
const API_URL: &str = "https://hipapi1.s3file.top";
const READER_HOST: &str = "reader.hipmh.top";
const COVER_URL: &str = "https://cover.s3imgs.top";
const SOURCE_ID: i64 = 10_879_178_251_255_350;
const LINE_PREF: &str = "line";
const LINE_1: &str = "line1";
const LINE_2: &str = "line2";

const ENCODED_ALPHABET: &str = "_-9876543210abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DECODED_ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const DECOY_SID_FACTOR: i128 = 0x9E37_79B1;
const DECOY_SIZE_FACTOR: i128 = 0x85EB_CA6B;

const SORT_VALUES: &[(&str, &str)] =
    &[("熱門", "popular"), ("更新", "updated"), ("最新", "latest")];
const CATEGORY_VALUES: &[(&str, &str)] =
    &[("全部", ""), ("韩漫", "1"), ("国漫", "2"), ("日漫", "3")];
const STATUS_VALUES: &[(&str, &str)] =
    &[("全部", ""), ("連載中", "ongoing"), ("已完結", "completed")];
const GENRE_VALUES: &[(&str, &str)] = &[
    ("全部", ""),
    ("剧情", "3"),
    ("穿越", "20"),
    ("玄幻", "27"),
    ("大女主", "30"),
    ("复仇", "31"),
    ("逆袭", "32"),
    ("冒险", "38"),
    ("武侠", "39"),
    ("动作", "40"),
    ("宫斗", "44"),
    ("重生", "46"),
    ("异能", "51"),
    ("系统", "67"),
    ("大人系", "288"),
];

pub struct Xipimanhua {
    info: SourceInfo,
    net: Net,
    now: Clock,
    line: Mutex<String>,
}

impl Xipimanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "嬉皮漫畫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("嬉皮漫畫 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            line: Mutex::new(LINE_1.to_owned()),
        }
    }

    fn line(&self) -> String {
        self.line
            .lock()
            .map_or_else(|_| LINE_1.to_owned(), |guard| guard.clone())
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let envelope: ApiResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let data = envelope.data.ok_or_else(|| {
            SourceError::Other(format!(
                "API 錯誤：{}",
                envelope.message.unwrap_or_default()
            ))
        })?;
        serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn manga_list(
        &self,
        page: i32,
        sort: &str,
        category: Option<&str>,
        genre: Option<&str>,
        status: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/v1/mangas"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in [("category", category), ("genre", genre), ("status", status)] {
                if let Some(value) = value.filter(|value| !value.is_empty()) {
                    pairs.append_pair(key, value);
                }
            }
            pairs.append_pair("sort", sort);
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("per_page", "18");
            if sort != "popular" {
                pairs.append_pair("_", &(self.now)().to_string());
            }
        }
        let data: MangaListDto = self.get_json(url.to_string()).await?;
        Ok(MangasPage {
            mangas: data.items.iter().map(MangaListItemDto::to_smanga).collect(),
            has_next_page: data.page < data.total_pages,
        })
    }

    async fn manga_details(&self, mid: &str) -> Result<SManga, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/v1/manga"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("mid", mid);
        let dto: MangaDto = self.get_json(url.to_string()).await?;
        let mut manga = dto.to_smanga();
        mid.clone_into(&mut manga.url);
        manga.initialized = true;
        Ok(manga)
    }

    async fn chapter_page(
        &self,
        mid: &str,
        page: i32,
        cache_buster: &str,
    ) -> Result<ChapterListDto, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/v1/manga/chapters"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("mid", mid);
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("per_page", "50");
            pairs.append_pair("order", "desc");
            pairs.append_pair("_", cache_buster);
        }
        self.get_json(url.to_string()).await
    }

    async fn chapter_list(&self, mid: &str) -> Result<Vec<SChapter>, SourceError> {
        let cache_buster = (self.now)().to_string();
        let first = self.chapter_page(mid, 1, &cache_buster).await?;
        let mut chapters: Vec<SChapter> = first.items.iter().map(ChapterDto::to_schapter).collect();
        for page in 2..=first.total_pages {
            let next = self.chapter_page(mid, page, &cache_buster).await?;
            chapters.extend(next.items.iter().map(ChapterDto::to_schapter));
        }
        Ok(chapters)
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

fn filter_value(entries: &'static [(&'static str, &'static str)], state: i32) -> &'static str {
    entries
        .get(usize::try_from(state).unwrap_or(usize::MAX))
        .map_or("", |(_, value)| *value)
}

#[derive(Deserialize)]
struct ApiResponse {
    message: Option<String>,
    data: Option<Value>,
}

#[derive(Deserialize)]
struct MangaListDto {
    items: Vec<MangaListItemDto>,
    page: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
struct MangaListItemDto {
    mid: String,
    title: String,
    #[serde(rename = "vertical_image_url", default)]
    cover: Option<String>,
}

impl MangaListItemDto {
    fn to_smanga(&self) -> SManga {
        manga_of(&self.mid, &self.title, self.cover.as_deref())
    }
}

#[derive(Deserialize)]
struct SearchDto {
    data: Vec<SearchItemDto>,
    page: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
struct SearchItemDto {
    id: String,
    title: String,
    #[serde(rename = "vertical_image_url", default)]
    cover: Option<String>,
}

impl SearchItemDto {
    fn to_smanga(&self) -> SManga {
        manga_of(&self.id, &self.title, self.cover.as_deref())
    }
}

fn manga_of(works_path: &str, title: &str, cover: Option<&str>) -> SManga {
    SManga {
        url: works_path
            .split_once('-')
            .map_or(works_path, |(mid, _)| mid)
            .to_owned(),
        title: Some(title.trim().to_owned()),
        thumbnail_url: cover.map(|path| format!("{COVER_URL}{path}")),
        ..SManga::default()
    }
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    authors: Vec<NameDto>,
    #[serde(default)]
    categories: Vec<NameDto>,
    #[serde(default)]
    genres: Vec<NameDto>,
    #[serde(default)]
    tags: Vec<NameDto>,
    #[serde(default)]
    alt_titles: Vec<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(rename = "vertical_image_url", default)]
    cover: Option<String>,
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        let title = self.title.trim();
        let author = self
            .authors
            .iter()
            .map(|name| name.name.trim())
            .collect::<Vec<_>>()
            .join(", ");
        let mut distinct_genres: Vec<&str> = Vec::new();
        for name in self
            .categories
            .iter()
            .chain(self.genres.iter())
            .chain(self.tags.iter())
            .map(|item| item.name.trim())
        {
            if !distinct_genres.contains(&name) {
                distinct_genres.push(name);
            }
        }

        let filtered_alts: Vec<String> = self
            .alt_titles
            .iter()
            .filter(|alt| alt.trim() != title)
            .cloned()
            .collect();
        let mut description = ext_common::markdown::MarkdownDescription::default();
        if let Some(text) = &self.description {
            description.description_text(text);
        }

        SManga {
            title: Some(title.to_owned()),
            description: description.build(),
            author: (!author.is_empty()).then_some(author),
            alt_titles: filtered_alts,
            genres: distinct_genres.into_iter().map(str::to_owned).collect(),

            status: match self.status.as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                _ => 0,
            },
            thumbnail_url: self
                .cover
                .as_deref()
                .map(|path| format!("{COVER_URL}{path}")),
            ..SManga::default()
        }
    }
}

#[derive(Clone, Deserialize)]
struct NameDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterListDto {
    items: Vec<ChapterDto>,
    total_pages: i32,
}

#[derive(Deserialize)]
struct ChapterDto {
    hid: String,
    title: String,
    #[serde(rename = "updated_at", default)]
    updated_at: Option<String>,
}

fn chinese_numeral(c: char) -> bool {
    "零〇一二两兩三四五六七八九十百千".contains(c)
}
fn number_prefix(text: &str) -> &str {
    let digits = text.trim_start_matches(|c: char| c.is_ascii_digit());
    if digits.len() == text.len() {
        return &text[..text.len() - text.trim_start_matches(chinese_numeral).len()];
    }
    let rest = digits
        .strip_prefix('.')
        .filter(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        .map_or(digits, |s| {
            s.trim_start_matches(|c: char| c.is_ascii_digit())
        });
    &text[..text.len() - rest.len()]
}
fn number_token(title: &str) -> Option<&str> {
    for (i, c) in title.char_indices() {
        if !c.is_ascii_digit() && !chinese_numeral(c) {
            continue;
        }
        let text = title.get(i..)?;
        let token = number_prefix(text);
        if text
            .get(token.len()..)?
            .trim_start()
            .starts_with(['话', '話', '章', '回', '集'])
        {
            return Some(token);
        }
    }
    if let Some(value) = title
        .split('第')
        .skip(1)
        .map(|s| number_prefix(s.trim_start()))
        .find(|s| !s.is_empty())
    {
        return Some(value);
    }
    let text = title.strip_prefix('[').unwrap_or(title);
    let token = number_prefix(text);
    let rest = text.get(token.len()..)?;
    let valid = if title.starts_with('[') {
        rest.starts_with(']')
    } else {
        rest.is_empty()
            || rest.starts_with(char::is_whitespace)
            || rest.starts_with([':', '：', '.', '．', '。'])
    };
    (valid && !token.is_empty() && token.chars().all(chinese_numeral)).then_some(token)
}
fn chapter_value(title: &str) -> Option<f64> {
    let token = number_token(title)?;
    if let Ok(value) = token.parse() {
        return Some(value);
    }
    let normalized = token.replace('〇', "零").replace(['两', '兩'], "二");
    let mut total = 0.0;
    let mut digit = 0.0;
    for c in normalized.chars() {
        let unit = match c {
            '十' => 10.0,
            '百' => 100.0,
            '千' => 1000.0,
            _ => {
                let n = "零一二三四五六七八九".chars().position(|d| d == c)?;
                digit = digit * 10.0 + f64::from(u8::try_from(n).ok()?);
                continue;
            }
        };
        total += if c == '十' && digit == 0.0 {
            10.0
        } else {
            digit * unit
        };
        digit = 0.0;
    }
    Some(total + digit)
}
impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        let number = chapter_value(&self.title);
        SChapter {
            url: self.hid.clone(),
            name: self.title.clone(),
            number: number.map(ext_common::metadata::chapter_number_string),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter number uses f32 alongside the full precision string"
            )]
            chapter_number: number.map_or(-1.0, |n| n as f32),
            date_upload: parse_instant(self.updated_at.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterPagesDto {
    images: Value,
    order_id: i64,
    sid: i64,
    line: i32,
}

fn parse_instant(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    DateTime::parse_from_rfc3339(text).map_or(0, |datetime| datetime.timestamp_millis())
}

fn decode_base64(text: &str) -> Result<String, SourceError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    String::from_utf8(bytes).map_err(|error| SourceError::Other(error.to_string()))
}

fn encode_base64(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(text.as_bytes())
}

fn decode_images(encoded: &str) -> Result<Vec<String>, SourceError> {
    let body = encoded.strip_prefix("qM9").unwrap_or(encoded);
    let body = body.strip_suffix("Z7").unwrap_or(body);
    let length = body.len();
    if length < 5 {
        return Err(SourceError::Other("invalid page list".to_owned()));
    }
    let tail_length = (length - 5) / 3;
    let head_length = (length - 5 - tail_length) / 2;
    let head = body.get(..head_length).unwrap_or("");
    let mid = body
        .get(head_length + 2..length - 3 - tail_length)
        .unwrap_or("");
    let tail = body.get(length - tail_length..).unwrap_or("");
    let mut joined = String::with_capacity(length);
    joined.push_str(tail);
    joined.push_str(head);
    joined.push_str(mid);
    let mut base64 = String::with_capacity(length);
    for (index, block) in joined.as_bytes().chunks(7).enumerate() {
        let block =
            std::str::from_utf8(block).map_err(|error| SourceError::Other(error.to_string()))?;
        if index % 2 == 1 {
            base64.extend(block.chars().rev());
        } else {
            base64.push_str(block);
        }
    }
    let mut mapped = String::with_capacity(base64.len());
    for character in base64.chars() {
        let index = ENCODED_ALPHABET
            .chars()
            .position(|candidate| candidate == character)
            .ok_or_else(|| SourceError::Other("invalid page list character".to_owned()))?;
        let decoded = DECODED_ALPHABET
            .chars()
            .nth(index)
            .ok_or_else(|| SourceError::Other("invalid page list character".to_owned()))?;
        mapped.push(decoded);
    }
    let json = decode_base64(&mapped)?;
    serde_json::from_str(&json).map_err(|error| SourceError::Other(error.to_string()))
}

fn decoy_index(size: usize, order_id: i64, sid: i64) -> Option<usize> {
    if size == 0 {
        return None;
    }
    let size_value = i128::try_from(size).ok()?;
    let key = ((i128::from(sid) * DECOY_SID_FACTOR) ^ (size_value * DECOY_SIZE_FACTOR))
        .rem_euclid(size_value);
    let index = i128::from(order_id) ^ key;
    if index < 0 || index >= size_value {
        return None;
    }
    usize::try_from(index).ok()
}

fn image_base(line: i32, preference: &str) -> &'static str {
    if line == 9 {
        return match preference {
            LINE_2 => "https://hip-cf-s1.s3imgs.top",
            _ => "https://hip-tx-s1.s3imgs.top",
        };
    }
    match preference {
        LINE_2 => "https://hip-cf-1.s3imgs.top",
        _ => "https://hip-tx-1.s3imgs.top",
    }
}

#[async_trait]
impl Source for Xipimanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select =
            |name: &str, entries: &'static [(&'static str, &'static str)]| Filter::Select {
                name: name.to_owned(),
                values: entries
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            };
        Ok(vec![
            Filter::Header {
                name: "搜尋文字時不使用篩選".to_owned(),
            },
            select("排序", SORT_VALUES),
            select("地區", CATEGORY_VALUES),
            select("類型", GENRE_VALUES),
            select("狀態", STATUS_VALUES),
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::ListPreference {
            key: Some(LINE_PREF.to_owned()),
            title: Some("線路".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.line()),
            default: Some(LINE_1.to_owned()),
            entries: vec!["線路1".to_owned(), "線路2".to_owned()],
            entry_values: vec![LINE_1.to_owned(), LINE_2.to_owned()],
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.line.lock()
        {
            *guard = text;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, filter_value(SORT_VALUES, 0), None, None, None)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, filter_value(SORT_VALUES, 1), None, None, None)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut st = [0i32; 5];
        for change in filters {
            if let Some(state) = change.select_state
                && let Ok(position) = usize::try_from(change.position)
                && let Some(slot) = st.get_mut(position)
            {
                *slot = state;
            }
        }
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{API_URL}/v1/search"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("q", query.trim());
                pairs.append_pair("page", &page.to_string());
                pairs.append_pair("page_size", "20");
            }
            let data: SearchDto = self.get_json(url.to_string()).await?;
            let mut mangas: Vec<SManga> = Vec::new();
            for item in &data.data {
                let manga = item.to_smanga();
                if mangas.iter().any(|existing| existing.url == manga.url) {
                    continue;
                }
                mangas.push(manga);
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: data.page < data.total_pages,
            });
        }
        let sort = filter_value(SORT_VALUES, st[1]);
        let category = filter_value(CATEGORY_VALUES, st[2]);
        let genre = filter_value(GENRE_VALUES, st[3]);
        let status = filter_value(STATUS_VALUES, st[4]);
        self.manga_list(page, sort, Some(category), Some(genre), Some(status))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if details {
            self.manga_details(&manga.url).await?
        } else {
            manga.clone()
        };
        let list = if chapters_requested {
            self.chapter_list(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/works/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("https://{READER_HOST}/chapter/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let ids = decode_base64(
            chapter
                .url
                .split_once('-')
                .map_or(&chapter.url, |(ids, _)| ids),
        )?;
        let chapter_id = ids.split_once('-').map_or("", |(_, rest)| rest);
        let suffix = chapter.url.split_once('-').map_or("", |(_, rest)| rest);
        let api_hid = format!("{}-{suffix}", encode_base64(chapter_id));
        let mut url = Url::parse(&format!("{API_URL}/v2/chapter"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("hid", &api_hid);
        let data: ChapterPagesDto = self.get_json(url.to_string()).await?;
        let mut images = match &data.images {
            Value::String(encoded) => decode_images(encoded)?,
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => serde_json::from_value(other.clone())
                .map_err(|error| SourceError::Other(error.to_string()))?,
        };
        if !images.is_empty()
            && let Some(index) = decoy_index(images.len(), data.order_id, data.sid)
        {
            images.remove(index);
        }
        let base = Url::parse(image_base(data.line, &self.line()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: base.join(path).ok().map(|url| url.to_string()),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_images(images: &[&str]) -> String {
        let json = serde_json::to_string(images).unwrap();
        let base64 = encode_base64(&json);
        let mapped: String = base64
            .chars()
            .map(|character| {
                let index = DECODED_ALPHABET
                    .chars()
                    .position(|c| c == character)
                    .unwrap();
                ENCODED_ALPHABET.chars().nth(index).unwrap()
            })
            .collect();
        let reordered: String = mapped
            .as_bytes()
            .chunks(7)
            .enumerate()
            .flat_map(|(index, block)| {
                let text = std::str::from_utf8(block).unwrap().to_owned();
                if index % 2 == 1 {
                    text.chars().rev().collect::<Vec<_>>()
                } else {
                    text.chars().collect()
                }
            })
            .collect();
        let length = reordered.len();
        let tail_length = length / 3;
        let head_length = (length - tail_length) / 2;
        let tail = &reordered[..tail_length];
        let head = &reordered[tail_length..tail_length + head_length];
        let mid = &reordered[tail_length + head_length..];
        format!("qM9{head}AB{mid}CDE{tail}Z7")
    }

    #[test]
    fn decodes_obfuscated_page_list() {
        let images = ["/img/1.webp", "/img/2.webp", "/img/3.webp"];
        let encoded = encode_images(&images);
        assert_eq!(decode_images(&encoded).unwrap(), images);
    }

    #[test]
    fn locates_decoy_page() {
        assert_eq!(decoy_index(23, 18, 196_219), Some(6));
        assert_eq!(decoy_index(0, 18, 196_219), None);
    }

    #[test]
    fn picks_image_host_from_line() {
        assert_eq!(image_base(1, LINE_1), "https://hip-tx-1.s3imgs.top");
        assert_eq!(image_base(1, LINE_2), "https://hip-cf-1.s3imgs.top");
        assert_eq!(image_base(9, LINE_1), "https://hip-tx-s1.s3imgs.top");
        assert_eq!(image_base(9, LINE_2), "https://hip-cf-s1.s3imgs.top");
    }

    #[test]
    fn shortens_works_paths_to_mid() {
        let manga = manga_of("bToyMzQ3NQ-some-slug", " 一人之下 ", None);
        assert_eq!(manga.url, "bToyMzQ3NQ");
        assert_eq!(manga.title.as_deref(), Some("一人之下"));
    }

    #[test]
    fn reads_chapter_numerals() {
        for (title, expected) in [
            ("第十二話", Some(12.0)),
            ("第 12.5", Some(12.5)),
            ("二〇二四：序", Some(2024.0)),
            ("[兩百零一]", Some(201.0)),
            ("一些", None),
            ("第2卷 4章", Some(4.0)),
        ] {
            assert_eq!(chapter_value(title), expected);
        }
    }
    #[test]
    fn round_trips_chapter_ids() {
        let hid = "bToyMzQ3NS1jOjE5NjIxOQ-MjM0NzU6ODQzLjAw";
        let ids = decode_base64(hid.split_once('-').map_or(hid, |(ids, _)| ids)).unwrap();
        assert_eq!(ids, "m:23475-c:196219");
        assert_eq!(encode_base64("c:196219"), "YzoxOTYyMTk");
    }

    #[test]
    fn parses_updated_at() {
        let parsed = parse_instant(Some("2026-12-04T00:29:01.98832Z"));
        assert!(parsed > 0);
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("nope")), 0);
    }

    #[test]
    fn manga_details_include_tags_and_alt_titles() {
        let dto = MangaDto {
            title: " 主標題 ".to_owned(),
            description: Some("故事簡介".to_owned()),
            authors: vec![NameDto {
                name: "作者".to_owned(),
            }],
            categories: vec![NameDto {
                name: "韓漫".to_owned(),
            }],
            genres: vec![NameDto {
                name: "劇情".to_owned(),
            }],
            tags: vec![
                NameDto {
                    name: "劇情".to_owned(),
                },
                NameDto {
                    name: "熱血".to_owned(),
                },
            ],
            alt_titles: vec![
                "主標題".to_owned(),
                "別名一".to_owned(),
                "別名二".to_owned(),
            ],
            status: Some("ongoing".to_owned()),
            cover: Some("/cover.jpg".to_owned()),
        };
        let manga = dto.to_smanga();
        assert_eq!(manga.genres, ["韓漫", "劇情", "熱血"]);
        assert_eq!(manga.description.as_deref(), Some("故事簡介"));
    }
}
