#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::{Builder, element_to_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MIRRORS: &[(&str, &str); 3] = &[
    ("나미툰", "https://namee134.asia"),
    ("머니툰", "https://mtoon174.asia"),
    ("무료툰", "https://foc145.asia"),
];
const PREF_MIRROR: &str = "preferred_mirror";
const SOURCE_ID: i64 = 8_343_211_685_102_156_529;
const PAGE_SIZE: usize = 30;
const ONGOING: &str = "연재중";
const COMPLETED: &str = "완결";
const ALL_GENRES: &str = "전체";
const KOREA_OFFSET_MS: i64 = 9 * 60 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

const STATUS_OPTIONS: &[(&str, Option<&str>)] =
    &[("연재중", Some("연재중")), ("완결", Some("완결"))];
const GENRE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("전체", Some("전체")),
    ("판타지", Some("판타지")),
    ("액션", Some("액션")),
    ("개그", Some("개그")),
    ("미스터리", Some("미스터리")),
    ("로맨스", Some("로맨스")),
    ("드라마", Some("드라마")),
    ("무협", Some("무협")),
    ("스포츠", Some("스포츠")),
    ("일상", Some("일상")),
    ("학원", Some("학원")),
    ("성인", Some("성인")),
    ("BL", Some("BL")),
    ("SF", Some("SF")),
    ("시대극", Some("시대극")),
    ("기타", Some("기타")),
];
const DAY_OPTIONS: &[(&str, Option<&str>)] = &[
    ("전체", None),
    ("월", Some("1")),
    ("화", Some("2")),
    ("수", Some("3")),
    ("목", Some("4")),
    ("금", Some("5")),
    ("토", Some("6")),
    ("일", Some("0")),
    ("열흘", Some("7")),
];

#[derive(Deserialize)]
struct Webtoon {
    #[serde(rename = "wt_idx")]
    id: String,
    #[serde(rename = "wt_title")]
    title: String,
    #[serde(rename = "wt_thumb")]
    thumb: Option<String>,
    #[serde(rename = "wt_author")]
    author: Option<String>,
    #[serde(rename = "wt_company")]
    company: Option<String>,
    #[serde(rename = "wt_genre")]
    genre: Option<String>,
    #[serde(rename = "wt_fin")]
    progress: Option<String>,
}

impl Webtoon {
    fn status(&self) -> i32 {
        match self.progress.as_deref() {
            Some("연재중") => 1,
            Some("완결") => 2,
            _ => 0,
        }
    }

    fn to_manga(&self, base_url: &str) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .thumb
                .as_ref()
                .map(|thumb| format!("{base_url}/img/data/webtoon/{thumb}")),
            ..SManga::default()
        }
    }
}

pub struct NameeToon {
    info: SourceInfo,
    net: Net,
    now: Clock,
    mirror: Mutex<usize>,
}

impl NameeToon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "나미툰".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("나미툰 ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].1.to_owned()),
                home_url: Some(MIRRORS[0].1.to_owned()),
            },
            net,
            now,
            mirror: Mutex::new(0),
        }
    }

    fn mirror_index(&self) -> usize {
        self.mirror
            .lock()
            .map_or(0, |guard| (*guard).min(MIRRORS.len() - 1))
    }

    fn base_url(&self) -> &'static str {
        MIRRORS.get(self.mirror_index()).unwrap_or(&MIRRORS[0]).1
    }

    fn select(
        options: &[(&'static str, Option<&'static str>)],
        state: usize,
    ) -> Option<&'static str> {
        options.get(state).copied().and_then(|(_, value)| value)
    }

    fn state(filters: &[FilterChange], position: i32) -> Option<usize> {
        filters
            .iter()
            .find(|change| change.position == position)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
    }

    async fn get_entries(
        &self,
        page: i32,
        params: &[(&str, &str)],
    ) -> Result<Vec<Webtoon>, SourceError> {
        let base = self.base_url();
        let mut query: Vec<(String, String)> = params
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        query.push((
            "c".to_owned(),
            (usize::try_from((page - 1).max(0)).unwrap_or(0) * PAGE_SIZE).to_string(),
        ));
        let encoded = query
            .iter()
            .map(|(name, value)| format!("{}={}", query_encode(name), query_encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        let request = Request::post(format!("{base}/more.php?{encoded}"), Vec::new())
            .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn search_entries(
        &self,
        page: i32,
        text: &str,
    ) -> Result<Vec<Vec<Webtoon>>, SourceError> {
        let search = text.trim().replace('\'', "_");
        let mut results = Vec::new();
        for status in [ONGOING, COMPLETED] {
            results.push(
                self.get_entries(page, &[("search", &search), ("wt_fin", status)])
                    .await?,
            );
        }
        Ok(results)
    }

    fn days_ago(&self, days: i64) -> i64 {
        let now = (self.now)();
        let day = (now + KOREA_OFFSET_MS).div_euclid(DAY_MS) - days;
        day * DAY_MS - KOREA_OFFSET_MS
    }

    fn parse_date(&self, text: Option<&str>) -> i64 {
        match text {
            Some("오늘") => self.days_ago(0),
            Some("어제") => self.days_ago(1),
            Some(text) => NaiveDate::parse_from_str(text, "%Y-%m-%d").map_or(0, |date| {
                date.and_hms_opt(0, 0, 0).map_or(0, |midnight| {
                    midnight.and_utc().timestamp_millis() - KOREA_OFFSET_MS
                })
            }),
            None => 0,
        }
    }

    fn parse_document(doc: &Html, base: &Url) -> Result<ParsedDetails, SourceError> {
        let title = doc
            .select(&selector(".book[data-title]")?)
            .next()
            .and_then(|element| element.attr("data-title"))
            .filter(|title| !title.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let thumbnail = doc
            .select(&selector(
                ".list_p_img img, .toon_sum_img img, .list_page_head img",
            )?)
            .next()
            .map(|image| abs_url(base, image, "src"));
        let description = doc
            .select(&selector(
                ".list_p_detail, .td_txt, .list_page_head_content p",
            )?)
            .next()
            .map(|element| element_to_markdown(element, base));
        Ok(ParsedDetails {
            title,
            thumbnail,
            description,
            genre_text: doc
                .select(&selector(".cate_type span:last-child, .toon_cate_btn")?)
                .next()
                .map(jsoup_text),
        })
    }

    fn parse_chapters(&self, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let items = selector(".list_data li")?;
        let links = selector("a[href*=\"detail.php\"]")?;
        let dates = selector(".l_d_d")?;
        let mut chapters = Vec::new();
        for item in doc.select(&items) {
            let link = item
                .select(&links)
                .next()
                .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
            let url = Url::parse(&abs_url(base, link, "href"))
                .ok()
                .and_then(|url| {
                    url.query_pairs()
                        .find(|(name, _)| name == "wi")
                        .map(|(_, value)| value.into_owned())
                })
                .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?;
            let date = item.select(&dates).next().map(jsoup_text);
            chapters.push(SChapter {
                url,
                name: jsoup_text(link),
                date_upload: self.parse_date(date.as_deref()),
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

struct ParsedDetails {
    title: String,
    thumbnail: Option<String>,
    description: Option<String>,
    genre_text: Option<String>,
}

fn build_details(id: &str, parsed: ParsedDetails, entry: Option<&Webtoon>) -> SManga {
    let genre = parsed
        .genre_text
        .or_else(|| entry.and_then(|entry| entry.genre.clone()))
        .map(|genre| {
            let mut seen: Vec<String> = Vec::new();
            let mut names = Vec::new();
            for name in genre.split([',', '/']) {
                let name = name.trim();
                if name.is_empty() || seen.iter().any(|seen| seen == name) {
                    continue;
                }
                seen.push(name.to_owned());
                names.push(name.to_owned());
            }
            names.join(", ")
        })
        .filter(|genre| !genre.is_empty());
    let mut description = Builder::default();
    description.info(&[entry.and_then(|entry| entry.company.as_deref())]);
    description.markdown(parsed.description);
    SManga {
        url: id.to_owned(),
        title: Some(parsed.title),
        thumbnail_url: parsed.thumbnail,
        author: entry.and_then(|entry| entry.author.clone()),
        description: description.build(),
        genre,
        status: entry.map_or(0, Webtoon::status),
        ..SManga::default()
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

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn response_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))
}

#[async_trait]
impl Source for NameeToon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, options: &[(&str, Option<&str>)]| Filter::Select {
            name: name.to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        };
        Ok(vec![
            Filter::Header {
                name: "검색어 입력 시 필터는 무시됩니다".to_owned(),
            },
            Filter::Header {
                name: "요일을 고르면 장르는 무시됩니다".to_owned(),
            },
            select("상태", STATUS_OPTIONS),
            select("장르", GENRE_OPTIONS),
            select("요일", DAY_OPTIONS),
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some("Preferred Mirror".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.mirror_index().to_string()),
            default: Some("0".to_owned()),
            entries: MIRRORS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(raw) = value
            && let Ok(mut guard) = self.mirror.lock()
        {
            let parsed = raw.parse::<usize>().unwrap_or(0);
            *guard = parsed.min(MIRRORS.len() - 1);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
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
        let base = self.base_url();
        if !query.trim().is_empty() {
            let results = self.search_entries(page, query).await?;
            let has_next_page = results.iter().any(|entries| entries.len() == PAGE_SIZE);
            let mangas = results
                .iter()
                .flatten()
                .map(|entry| entry.to_manga(base))
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page,
            });
        }
        let status = Self::state(filters, 2)
            .and_then(|state| Self::select(STATUS_OPTIONS, state))
            .unwrap_or(ONGOING);
        let day = Self::state(filters, 4).and_then(|state| Self::select(DAY_OPTIONS, state));
        let genre = Self::state(filters, 3)
            .and_then(|state| Self::select(GENRE_OPTIONS, state))
            .unwrap_or(ALL_GENRES);
        let params = match day {
            Some(day) => vec![("wt_fin", status), ("w", day)],
            None => vec![("wt_fin", status), ("cate", genre)],
        };
        let entries = self.get_entries(page, &params).await?;
        Ok(MangasPage {
            has_next_page: entries.len() == PAGE_SIZE,
            mangas: entries.iter().map(|entry| entry.to_manga(base)).collect(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{}/list.php?i={}",
                self.base_url(),
                manga.url
            )))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let (parsed, chapters) = {
            let doc = Html::parse_document(&response.text());
            let parsed = if fetch_details {
                Some(Self::parse_document(&doc, &base)?)
            } else {
                None
            };
            let chapters = self.parse_chapters(&doc, &base)?;
            (parsed, chapters)
        };
        let mut details = match parsed {
            Some(parsed) => {
                let entry = self
                    .search_entries(1, &parsed.title)
                    .await?
                    .into_iter()
                    .flatten()
                    .find(|entry| entry.id == manga.url);
                build_details(&manga.url, parsed, entry.as_ref())
            }
            None => manga,
        };
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{base}/list.php?i={}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}/detail.php?wi={}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{}/detail.php?wi={}",
                self.base_url(),
                chapter.url
            )))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        Ok(doc
            .select(&selector(".toon_view img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn source(net: Net, now: i64) -> NameeToon {
        NameeToon::new("ko", net, Arc::new(move || now))
    }

    #[test]
    fn resolves_the_mirror_host() {
        let toon = source(Net::Tape(".".into()), 0);
        assert_eq!(toon.base_url(), "https://namee134.asia");
        assert_eq!(toon.info.base_url.as_deref(), Some("https://namee134.asia"));
        assert!(toon.info.is_configurable);
        assert!(!toon.info.supports_latest);
    }

    #[test]
    fn computes_relative_days_in_korean_time() {
        let toon = source(Net::Tape(".".into()), 1_796_572_242_661);
        assert_eq!(toon.days_ago(0), 1_796_569_200_000);
        assert_eq!(toon.days_ago(1), 1_796_569_200_000 - 86_400_000);
        assert_eq!(toon.parse_date(Some("오늘")), 1_796_569_200_000);
        assert_eq!(toon.parse_date(Some("어제")), 1_796_482_800_000);
        assert_eq!(toon.parse_date(Some("2018-07-18")), 1_531_839_600_000);
        assert_eq!(toon.parse_date(None), 0);
    }

    #[test]
    fn encodes_query_values_strictly() {
        assert_eq!(query_encode("연재중"), "%EC%97%B0%EC%9E%AC%EC%A4%91");
        assert_eq!(query_encode("love"), "love");
    }

    #[test]
    fn reads_filter_states_by_position() {
        let filters = [FilterChange {
            position: 2,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        let state = NameeToon::state(&filters, 2).unwrap();
        assert_eq!(NameeToon::select(STATUS_OPTIONS, state), Some("완결"));
        assert_eq!(NameeToon::state(&filters, 4), None);
        assert_eq!(NameeToon::select(DAY_OPTIONS, 0), None);
        assert_eq!(NameeToon::select(DAY_OPTIONS, 7), Some("0"));
    }

    #[test]
    fn maps_progress_to_status() {
        let webtoon: Webtoon = serde_json::from_str(
            r#"{"wt_idx":"1","wt_title":"t","wt_thumb":"a.jpg","wt_fin":"완결"}"#,
        )
        .unwrap();
        assert_eq!(webtoon.status(), 2);
        assert_eq!(
            webtoon
                .to_manga("https://namee134.asia")
                .thumbnail_url
                .as_deref(),
            Some("https://namee134.asia/img/data/webtoon/a.jpg")
        );
    }
}
