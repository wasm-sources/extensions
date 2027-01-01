mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::html::{abs_url, document_base, jsoup_text, parse_selector, select_first};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 5_291_930_108_967_632_324;
const BASE_URL: &str = "https://www.lolobun.com";
const COVER_URL: &str = "https://osrs.sfacg.com/web/comic/images/Logo";
const HIDE_LOCKED_PREF: &str = "hide_locked_chapters";

#[derive(Deserialize)]
struct StatusDto {
    #[serde(rename = "errorCode")]
    error_code: i32,
    msg: Option<String>,
}

#[derive(Deserialize)]
struct ResponseDto<T> {
    status: StatusDto,
    data: Option<T>,
}

impl<T> ResponseDto<T> {
    fn require_data(self) -> Result<T, SourceError> {
        self.data.ok_or_else(|| {
            SourceError::Other(
                self.status.msg.unwrap_or_else(|| {
                    format!("Request failed with code {}", self.status.error_code)
                }),
            )
        })
    }
}

#[derive(Deserialize)]
struct SearchDto {
    #[serde(rename = "HasMore")]
    has_more: bool,
    #[serde(rename = "Items")]
    items: Vec<SearchItemDto>,
}

#[derive(Deserialize)]
struct SearchItemDto {
    #[serde(rename = "EntityId")]
    id: i64,
    #[serde(rename = "Title")]
    title: String,
    #[serde(rename = "Cover")]
    cover: Option<String>,
}

impl SearchItemDto {
    fn into_manga(self) -> SManga {
        let thumbnail_url = self.cover.map(|cover| {
            if cover.starts_with("http") {
                cover
            } else {
                format!("{COVER_URL}/{cover}")
            }
        });
        SManga {
            url: self.id.to_string(),
            title: Some(self.title),
            thumbnail_url,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub struct Lolobun {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    hide_locked: Mutex<bool>,
}

impl Lolobun {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LoLoBun".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("LoLoBun ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            hide_locked: Mutex::new(false),
        }
    }

    fn is_hidden(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide locked chapters".to_owned()),
            summary: Some(
                "Don't list paid chapters (🔒). Refresh a comic's chapter list to apply."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.is_hidden()),
            default: false,
        }]
    }
}

#[async_trait]
impl Source for Lolobun {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        let item_selector = parse_selector(".section-item")?;
        let link_selector = parse_selector("a.name")?;
        let comic_selector = parse_selector("a.name[href^='/c/']")?;
        let image_selector = parse_selector("img.cover")?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for item in document.select(&item_selector) {
            if item.select(&comic_selector).next().is_none() {
                continue;
            }
            let Some(link) = item.select(&link_selector).next() else {
                continue;
            };
            let href = link.attr("href").unwrap_or_default();
            let id = href.rsplit('/').next().unwrap_or_default().to_owned();
            if !seen.insert(id.clone()) {
                continue;
            }
            mangas.push(SManga {
                url: id,
                title: Some(jsoup_text(link)),
                thumbnail_url: item
                    .select(&image_selector)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.popular(page).await;
        }
        let url = format!(
            "{BASE_URL}/ajax/Common.ashx?op=searchWorks&q={}&type=comic&pi={}",
            encode_query(query.trim()),
            page - 1
        );
        let body = self.get_text(&url).await?;
        let response: ResponseDto<SearchDto> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let result = response.require_data()?;
        Ok(MangasPage {
            mangas: result
                .items
                .into_iter()
                .map(SearchItemDto::into_manga)
                .collect(),
            has_next_page: result.has_more,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
            && let PrefValue::Bool(hide) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hide;
        }
        Ok(self.preferences_list())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self
            .get_document(&format!("{BASE_URL}/c/{}", manga.url))
            .await?;
        let mut details = parse_details(&document, &base)?;
        details.url = manga.url;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&document, self.is_hidden())?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/c/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/c/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chap_id = chapter.url.rsplit('/').next().unwrap_or_default();
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("chapId", chap_id)
            .finish();
        let request = Request::post(
            format!("{BASE_URL}/ajax/comic.ashx?op=getChapterPic"),
            body.into_bytes(),
        )
        .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        let parsed: ResponseDto<Vec<String>> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let images = parsed.require_data()?;
        Ok(images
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
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

impl Lolobun {
    async fn get_text(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = select_first(document, ".header-item-info .name")?
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url =
        select_first(document, "img.header-item-cover")?.map(|image| abs_url(base, image, "src"));
    let description = select_first(document, "#comic-desc")?
        .map(|element| element.text().collect::<String>().trim().to_owned())
        .filter(|text| !text.is_empty());
    let info =
        select_first(document, ".header-item-info .info")?.map_or_else(String::new, jsoup_text);
    let parts: Vec<&str> = info.split('·').map(str::trim).collect();
    let status = match parts.first().map(|part| part.to_lowercase()).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        _ => 0,
    };
    let genre = Some(parts.iter().skip(1).copied().collect::<Vec<_>>().join(", "))
        .filter(|genre| !genre.is_empty());
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        thumbnail_url,
        artist: None,
        author: None,
        description,
        genre,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(document: &Html, hide_locked: bool) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector(".catalog-list .catalog-item")?;
    let link_selector = parse_selector(".title a")?;
    let lock_selector = parse_selector(".icon-box img[src*='lock']")?;
    let items = document.select(&item_selector).collect::<Vec<_>>();
    let latest_date = select_first(document, ".lastest-update-time")?
        .map(jsoup_text)
        .map_or(0, |text| parse_date(&text));
    let mut previous_number = 0.0_f32;
    let mut extras_since_previous = 0.0_f32;
    let mut chapters = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(link) = item.select(&link_selector).next() else {
            continue;
        };
        let title = jsoup_text(link);
        let chapter_number = if let Some(number) = match_chapter_number(&title) {
            previous_number = number;
            extras_since_previous = 0.0;
            number
        } else {
            extras_since_previous += 1.0;
            previous_number + extras_since_previous / 100.0
        };
        let locked = item.select(&lock_selector).next().is_some();
        if locked && hide_locked {
            continue;
        }
        let href = link.attr("href").unwrap_or_default();
        let url = href
            .split_once("/c/")
            .map_or_else(|| href.to_owned(), |(_, rest)| rest.to_owned());
        chapters.push(SChapter {
            url,
            name: if locked {
                format!("🔒 {title}")
            } else {
                title
            },
            chapter_number,
            scanlator: None,
            date_upload: if index == items.len() - 1 {
                latest_date
            } else {
                0
            },
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn match_chapter_number(title: &str) -> Option<f32> {
    let lower = title.to_lowercase();
    let rest = lower.strip_prefix("chapter")?;
    let number = rest.trim_start();
    if number.is_empty() || !number.starts_with(|ch: char| ch.is_ascii_digit()) {
        return None;
    }
    let mut seen_dot = false;
    for ch in number.chars() {
        if ch.is_ascii_digit() {
            continue;
        }
        if ch == '.' && !seen_dot {
            seen_dot = true;
            continue;
        }
        return None;
    }
    number.parse().ok()
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, "%m/%d/%Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'!'
            | b'$'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b'+'
            | b','
            | b';'
            | b':'
            | b'@'
            | b'/'
            | b'?' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_titles_must_match_entirely() {
        assert_eq!(match_chapter_number("chapter180"), Some(180.0));
        assert_eq!(match_chapter_number("chapter 12.5"), Some(12.5));
        assert_eq!(match_chapter_number("Extra 01"), None);
        assert_eq!(match_chapter_number("chapter180 extra"), None);
    }

    #[test]
    fn dates_are_month_day_year() {
        let expected = Local
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_date("12/01/2026"), expected);
    }
}
