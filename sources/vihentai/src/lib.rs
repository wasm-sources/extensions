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
    if text.contains("đã hoàn thành") {
        return 2;
    }
    if text.contains("đang tiến hành") {
        return 1;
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
            self.submit_password(&body).await?;
            let retry = self.net.send(Request::get(url)).await?.success()?;
            return Ok(Html::parse_document(&String::from_utf8_lossy(&retry.body)));
        }
        Ok(Html::parse_document(&body))
    }

    async fn submit_password(&self, html: &str) -> Result<(), SourceError> {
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
        .header("Referer", format!("{}/", self.base_url()));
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
        let title =
            text_of(doc, "span.grow.text-lg")?.ok_or_else(|| error("missing manga title"))?;
        let author = text_of(doc, "a[href*='/tac-gia/']")?;
        let genre_selector = parse_selector("div.mt-2.flex.flex-wrap.gap-1 a[href*='/the-loai/']")?;
        let genre = doc
            .select(&genre_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let cover_selector = parse_selector("div.cover-frame div.cover, div.cover-frame")?;
        let thumbnail_url = background_image(doc.select(&cover_selector).next());
        let raw_description = raw_text_trim(doc, "div.mg-plot [x-ref='content']")?;
        let description = if raw_description.is_empty() {
            meta_description(doc)?
        } else {
            Some(raw_description)
        };
        let status = text_of(
            doc,
            "a[href*='filter[status]'] span, a[href*='filter%5Bstatus%5D'] span",
        )?
        .map_or(0, |text| status_code(&text));
        Ok(SManga {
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
        let row_selector = parse_selector("ul.overflow-y-auto > li")?;
        let link_selector = parse_selector("a[href*='/truyen/']")?;
        let name_selector = parse_selector("span.truncate.text-ellipsis")?;
        let date_selector = parse_selector("span.timeago[datetime]")?;
        let mut chapters: Vec<SChapter> = Vec::new();
        for row in doc.select(&row_selector) {
            let Some(link) = row.select(&link_selector).next() else {
                continue;
            };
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
        Ok(Some(
            self.manga_update(manga, Vec::new(), true, false)
                .await?
                .manga,
        ))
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
