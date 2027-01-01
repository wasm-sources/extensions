#[cfg(target_arch = "wasm32")]
mod wasm;

mod packer;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MIRRORS: &[(&str, &str); 2] = &[
    ("vi-hentai.moe", "https://vi-hentai.moe"),
    ("vi-hentai.pro", "https://vi-hentai.pro"),
];
const SOURCE_ID: i64 = 4_004_369_226_840_135_398;
const DEFAULT_PASSWORD: &str = "5";
const PREF_MIRROR: &str = "preferred_mirror";
const PREF_PASSWORD: &str = "website_password";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: &[(&str, &str)] = &[
    ("Xem nhiều", "-views"),
    ("Mới cập nhật", "-updated_at"),
    ("Mới nhất", "-created_at"),
    ("Cũ nhất", "created_at"),
    ("A-Z", "name"),
    ("Z-A", "-name"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Tất cả", "2,1"),
    ("Đang tiến hành", "2"),
    ("Đã hoàn thành", "1"),
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

static BACKGROUND_IMAGE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"background-image:\s*url\(['"]?(.*?)['"]?\)"#).ok());
static WIRE_DATA: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"wire:initial-data="([^"]+)""#).ok());
static LIVEWIRE_TOKEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"livewire_token\s*=\s*'([^']+)'").ok());

#[derive(Deserialize)]
struct LivewireData {
    fingerprint: Value,
    #[serde(rename = "serverMemo")]
    server_memo: Value,
}

struct Prefs {
    mirror: usize,
    password: String,
}

pub struct Vihentai {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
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

fn raw_text(element: ElementRef<'_>) -> String {
    element.text().collect::<String>()
}

fn text_of(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(doc.select(&selector).next().map(jsoup_text))
}

fn abs_path(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let value = element.attr(attribute)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok().map(|url| url.path().to_owned())
}

fn background_image(element: Option<ElementRef<'_>>) -> Option<String> {
    let style = element?.attr("style")?;
    let regex = BACKGROUND_IMAGE.as_ref()?;
    regex
        .captures(style)
        .and_then(|capture| capture.get(1))
        .map(|url| url.as_str().to_owned())
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return 0;
    };
    let Ok(date) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(7 * 60 * 60) else {
        return 0;
    };
    zone.from_local_datetime(&date)
        .single()
        .map_or(0, |date| date.timestamp_millis())
}

fn status_code(text: &str) -> i32 {
    let text = text.to_lowercase();
    if text.contains("hoàn thành") {
        return 2;
    }
    if text.contains("tiến hành") {
        return 1;
    }
    if text.contains("tạm ngưng") || text.contains("tạm dừng") {
        return 6;
    }
    0
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn selected(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn unescape_entities(text: &str) -> String {
    let mut out = text.to_owned();
    for (entity, character) in [
        ("&quot;", "\""),
        ("&#34;", "\""),
        ("&#x22;", "\""),
        ("&#39;", "'"),
        ("&#x27;", "'"),
        ("&apos;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&#x2F;", "/"),
        ("&#47;", "/"),
    ] {
        out = out.replace(entity, character);
    }
    out.replace("&amp;", "&")
}

impl Vihentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ViHentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("ViHentai ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].1.to_owned()),
                home_url: Some(MIRRORS[0].1.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs {
                mirror: 0,
                password: DEFAULT_PASSWORD.to_owned(),
            }),
        }
    }

    fn mirror(&self) -> usize {
        match self.prefs.lock() {
            Ok(prefs) => prefs.mirror.min(MIRRORS.len() - 1),
            Err(_) => 0,
        }
    }

    fn base_url(&self) -> &'static str {
        MIRRORS
            .get(self.mirror())
            .map_or(MIRRORS[0].1, |(_, url)| *url)
    }

    fn password(&self) -> String {
        let password = match self.prefs.lock() {
            Ok(prefs) => prefs.password.clone(),
            Err(_) => String::new(),
        };
        if password.trim().is_empty() {
            DEFAULT_PASSWORD.to_owned()
        } else {
            password
        }
    }

    async fn fetch_document(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = String::from_utf8_lossy(&response.body).into_owned();
        if body.contains("wire:initial-data") && body.contains("enter-secret") {
            self.submit_password(&body, url).await?;
            let retry = self.net.send(Request::get(url)).await?.success()?;
            return Ok(Html::parse_document(&String::from_utf8_lossy(&retry.body)));
        }
        Ok(Html::parse_document(&body))
    }

    async fn submit_password(&self, html: &str, page_url: &str) -> Result<(), SourceError> {
        let wire = WIRE_DATA
            .as_ref()
            .and_then(|regex| regex.captures(html))
            .and_then(|capture| capture.get(1))
            .map(|matched| unescape_entities(matched.as_str()))
            .ok_or_else(|| error("Gate: wire:initial-data not found"))?;
        let csrf = LIVEWIRE_TOKEN
            .as_ref()
            .and_then(|regex| regex.captures(html))
            .and_then(|capture| capture.get(1))
            .map(|matched| matched.as_str().to_owned())
            .ok_or_else(|| error("Gate: CSRF token not found"))?;
        let data: LivewireData = serde_json::from_str(&wire)
            .map_err(|error| SourceError::Other(format!("Gate: {error}")))?;
        let payload = json!({
            "fingerprint": data.fingerprint,
            "serverMemo": data.server_memo,
            "updates": [
                {
                    "type": "syncInput",
                    "payload": {"id": "s1", "name": "password", "value": self.password()},
                },
                {
                    "type": "callMethod",
                    "payload": {"id": "c1", "method": "submit", "params": []},
                },
            ],
        });
        let body = serde_json::to_vec(&payload)
            .map_err(|error| SourceError::Other(format!("Gate: {error}")))?;
        let request = Request::post(
            format!("{}/livewire/message/enter-secret", self.base_url()),
            body,
        )
        .header("Content-Type", "application/json")
        .header("X-CSRF-TOKEN", csrf)
        .header("X-Livewire", "true")
        .header("Accept", "text/html, application/xhtml+xml")
        .header("Referer", page_url)
        .header("Origin", self.base_url())
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Site", "same-origin");
        self.net.send(request).await?;
        Ok(())
    }

    fn parse_manga_page(doc: &Html, url: &Url) -> Result<MangasPage, SourceError> {
        let row_selector = parse_selector("div.manga-vertical")?;
        let link_selector = parse_selector("div.p-2 a")?;
        let cover_selector = parse_selector("div.cover")?;
        let mut mangas = Vec::new();
        for row in doc.select(&row_selector) {
            let link = row
                .select(&link_selector)
                .next()
                .ok_or_else(|| error("missing manga link"))?;
            mangas.push(SManga {
                url: abs_path(url, link, "href").unwrap_or_default(),
                title: Some(jsoup_text(link)),
                thumbnail_url: background_image(row.select(&cover_selector).next()),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        let current_page = url
            .query_pairs()
            .find(|(key, _)| key == "page")
            .and_then(|(_, value)| value.parse::<i32>().ok())
            .unwrap_or(1);
        let next_selector = parse_selector(&format!("a[href*='page={}']", current_page + 1))?;
        let has_next_page = doc.select(&next_selector).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
        let title = text_of(doc, "div.flex.flex-row.line-clamp-1 span.grow.text-lg")?
            .or(text_of(doc, "span.grow.text-lg")?)
            .ok_or_else(|| error("missing manga title"))?;
        let alt_selector = parse_selector(":scope > span:not(.font-semibold)")?;
        let aliases = info_row(doc, "Tên khác:")?
            .and_then(|row| row.select(&alt_selector).next())
            .map_or_default(jsoup_text);
        let mut seen = std::collections::HashSet::new();
        let alt_titles = aliases
            .split('|')
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != title && seen.insert(*s))
            .map(str::to_owned)
            .collect();
        let authors = chip_names(doc, "Tác giả:", "a[href^='/tac-gia/']")?;
        let author = text_of(doc, "a[href*='/tac-gia/']")?
            .or_else(|| (!authors.is_empty()).then(|| authors.join(", ")));
        let genres = chip_names(doc, "Thể loại:", "a[href^='/the-loai/']")?;
        let genre = doc
            .select(&parse_selector(
                "div.mt-2.flex.flex-wrap.gap-1 a[href*='/the-loai/']",
            )?)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let views = info_row(doc, "Lượt xem:")?
            .map(stat_value)
            .transpose()?
            .flatten();
        let followers = doc
            .select(&parse_selector("span")?)
            .map(jsoup_text)
            .find_map(|s| {
                s.strip_prefix("Theo dõi (")?
                    .split_once(')')?
                    .0
                    .parse()
                    .ok()
            });
        let cover_selector = parse_selector("div.cover-frame div.cover, div.cover-frame")?;
        let thumbnail_url = background_image(doc.select(&cover_selector).next());
        let raw_description = raw_text_trim(doc, "div.mg-plot [x-ref='content']")?;
        let description = if raw_description.is_empty() {
            meta_description(doc)?
        } else {
            Some(raw_description)
        };
        let status = info_row(doc, "Tình trạng:")?.map_or(0, |row| status_code(&jsoup_text(row)));
        Ok(SManga {
            alt_titles,
            original_language: genres
                .iter()
                .find_map(|s| ext_common::metadata::comic_type_language(s))
                .map(str::to_owned),
            genres,
            content_rating: Some(ext_common::api::ContentRating::Adults),
            stats: ext_common::api::MangaStats {
                views,
                followers,
                likes: None,
            },
            extra_info: details_extra(doc)?,
            url: manga.url.clone(),
            title: Some(title),
            author,
            genre: Some(genre),
            thumbnail_url,
            description,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let row_selector = parse_selector("ul.overflow-y-auto li")?;
        let link_selector = parse_selector("a[href^='/truyen/']")?;
        let team_selector = parse_selector("a[href^='/thanh-vien/']")?;
        let name_selector = parse_selector("a span.truncate.text-ellipsis")?;
        let date_selector = parse_selector("span.timeago[datetime]")?;
        let mut chapters: Vec<SChapter> = Vec::new();
        for row in doc.select(&row_selector) {
            let Some(link) = row.select(&link_selector).next() else {
                continue;
            };
            if link.attr("href").unwrap_or_default().matches('/').count() <= 2
                || row.select(&date_selector).next().is_none()
            {
                continue;
            }
            let mut seen = std::collections::HashSet::new();
            let scanlators = row
                .select(&team_selector)
                .map(jsoup_text)
                .filter(|s| !s.is_empty() && seen.insert(s.clone()))
                .collect();
            let name = row.select(&name_selector).next().map_or_default(jsoup_text);
            if name.is_empty() {
                continue;
            }
            let date = row
                .select(&date_selector)
                .next()
                .and_then(|element| element.attr("datetime"));
            let chapter = SChapter {
                url: abs_path(base, link, "href").unwrap_or_default(),
                name,
                date_upload: parse_date(date),
                chapter_number: -1.0,
                scanlators,
                stats: ext_common::api::ChapterStats {
                    views: stat_value(row)?,
                    likes: None,
                },
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            };
            if !chapters.iter().any(|existing| existing.url == chapter.url) {
                chapters.push(chapter);
            }
        }
        Ok(chapters)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let mirror = self.mirror().to_string();
        vec![
            Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("Chọn tên miền".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(mirror),
                default: Some("0".to_owned()),
                entries: MIRRORS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
            },
            Preference::EditTextPreference {
                key: Some(PREF_PASSWORD.to_owned()),
                title: Some("Mật khẩu truy cập website".to_owned()),
                summary: Some(format!("Mặc định: {DEFAULT_PASSWORD}")),
                visible: true,
                enabled: true,
                current_value: Some(self.password()),
                default: Some(DEFAULT_PASSWORD.to_owned()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base =
            Url::parse(self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"truyen") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/truyen/{slug}"),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        };
        let doc = self
            .fetch_document(&format!("{}{}", self.base_url(), manga.url))
            .await?;
        Ok(Some(Self::parse_details(&doc, &manga)?))
    }
}

fn raw_text_trim(doc: &Html, css: &str) -> Result<String, SourceError> {
    let selector = parse_selector(css)?;
    Ok(doc
        .select(&selector)
        .next()
        .map_or_default(|element| raw_text(element).trim().to_owned()))
}

fn meta_description(doc: &Html) -> Result<Option<String>, SourceError> {
    let selector = parse_selector("meta[property='og:description']")?;
    Ok(doc
        .select(&selector)
        .next()
        .and_then(|element| element.attr("content"))
        .map(|content| {
            content
                .split(" - Việt Hentai")
                .next()
                .unwrap_or(content)
                .to_owned()
        }))
}

#[async_trait]
impl Source for Vihentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Trạng thái".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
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
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(text)) => {
                    prefs.mirror = text.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
                }
                (1, PrefValue::Text(text)) => prefs.password = text,
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/tim-kiem?sort=-views&filter[status]=2,1&page={page}",
            self.base_url()
        );
        let doc = self.fetch_document(&url).await?;
        let parsed = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        Self::parse_manga_page(&doc, &parsed)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/tim-kiem?sort=-updated_at&filter[status]=2,1&page={page}",
            self.base_url()
        );
        let doc = self.fetch_document(&url).await?;
        let parsed = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        Self::parse_manga_page(&doc, &parsed)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let sort = selected(filters, 0, SORTS);
        let status = selected(filters, 1, STATUSES);
        let mut url = format!(
            "{}/tim-kiem?sort={}&filter%5Bstatus%5D={}",
            self.base_url(),
            encode_query(&sort),
            encode_query(&status)
        );
        if !query.trim().is_empty() {
            url.push_str("&keyword=");
            url.push_str(&encode_query(query));
        }
        url.push_str("&page=");
        url.push_str(&page.to_string());
        let doc = self.fetch_document(&url).await?;
        let parsed = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        Self::parse_manga_page(&doc, &parsed)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.base_url(), manga.url);
        let doc = self.fetch_document(&url).await?;
        let details = Self::parse_details(&doc, &manga)?;
        let parsed = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapters = Self::parse_chapters(&doc, &parsed)?;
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
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.base_url(), chapter.url);
        let doc = self.fetch_document(&url).await?;
        let script_selector = parse_selector("script")?;
        let Some(script) = doc
            .select(&script_selector)
            .map(raw_text)
            .find(|script| script.contains("eval(function(h,u,n,t,e,r)"))
        else {
            return Ok(Vec::new());
        };
        let urls = packer::extract_image_urls(&script).unwrap_or_default();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = &text[start..];
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let (digits, suffix) = raw.split_at(end);
    let suffix = suffix
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    let scale = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1000.0,
        "M" => 1_000_000.0,
        "B" => 1_000_000_000.0,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * scale;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Round a scaled site count to the nearest integer"
    )]
    Some(value.round() as i64)
}

fn info_row<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let heading = parse_selector(":scope > span.font-semibold")?;
    Ok(doc
        .select(&parse_selector("div")?)
        .find(|row| row.select(&heading).next().map(jsoup_text).as_deref() == Some(label)))
}
fn chip_names(doc: &Html, label: &str, css: &str) -> Result<Vec<String>, SourceError> {
    let Some(row) = info_row(doc, label)? else {
        return Ok(Vec::new());
    };
    let counts = parse_selector(".abbreviation-number")?;
    Ok(row
        .select(&parse_selector(css)?)
        .map(|el| {
            let mut name = jsoup_text(el);
            for count in el.select(&counts) {
                name = name.replace(&jsoup_text(count), "");
            }
            name.trim().to_owned()
        })
        .filter(|s| !s.is_empty())
        .collect())
}
fn stat_value(row: ElementRef<'_>) -> Result<Option<i64>, SourceError> {
    if let Some(el) = row.select(&parse_selector(".abbreviation-number")?).next() {
        return Ok(el
            .attr("abbreviation")
            .and_then(|s| s.parse().ok())
            .or_else(|| parse_count(&jsoup_text(el))));
    }
    Ok(row
        .select(&parse_selector(":scope > span:not(.font-semibold)")?)
        .next()
        .and_then(|el| parse_count(&jsoup_text(el))))
}
fn details_extra(doc: &Html) -> Result<Vec<ext_common::api::ExtraInfo>, SourceError> {
    let code = parse_selector("span.font-bold")?;
    let date = parse_selector(":scope > span.timeago[datetime]")?;
    Ok([
        (
            "Nhóm dịch",
            Some(chip_names(doc, "Nhóm dịch:", "a[href^='/nhom-dich/']")?.join(", ")),
        ),
        (
            "Code",
            info_row(doc, "Code:")?
                .and_then(|row| row.select(&code).next())
                .map(jsoup_text),
        ),
        (
            "Lần cuối",
            info_row(doc, "Lần cuối:")?
                .and_then(|row| row.select(&date).next())
                .and_then(|el| el.attr("datetime"))
                .map(str::to_owned),
        ),
    ]
    .into_iter()
    .filter_map(|(label, value)| {
        value
            .filter(|s| !s.trim().is_empty())
            .map(|value| ext_common::api::ExtraInfo {
                label: label.into(),
                value,
            })
    })
    .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vihentai_dates_in_indochina_time() {
        assert_eq!(parse_date(Some("2026-10-14 10:33:43")), 1_791_948_823_000);
        assert_eq!(parse_date(Some("")), 0);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("nope")), 0);
    }

    #[test]
    fn maps_vietnamese_status_labels() {
        assert_eq!(status_code("Đã hoàn thành"), 2);
        assert_eq!(status_code("đang tiến hành"), 1);
        assert_eq!(status_code("khác"), 0);
    }

    #[test]
    fn encodes_search_values_like_okhttp() {
        assert_eq!(encode_query("2,1"), "2%2C1");
        assert_eq!(encode_query("-updated_at"), "-updated_at");
    }

    #[test]
    fn unescapes_attributes_before_parsing_json() {
        assert_eq!(
            unescape_entities(r#"{"a&quot;:1,&quot;b&quot;:&amp;}"#),
            r#"{"a":1,"b":&}"#
        );
    }
}
