#[cfg(target_arch = "wasm32")]
mod wasm;

mod descramble;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://boylove.cc";
const MIRRORS: &[(&str, &str)] = &[
    ("boylove.cc", "https://boylove.cc"),
    ("boylove4.xyz", "https://boylove4.xyz"),
];
const IMAGE_HOST: &str = "https://blcnimghost2.cc";
const SOURCE_ID: i64 = 1_471_112_097_704_477_289;
const PREF_MIRROR: &str = "preferred_mirror";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PARTS_COUNT_PARAM: &str = "scrambled_parts_count";
const VIP_HEADER: &str = "若要观看VIP漫画，请先在Webview中登录网站，并确认您的账户已达到Lv3";

const STATUS_NAMES: &[&str] = &["全部", "连载中", "已完结"];
const STATUS_KEYS: &[char; 3] = &['2', '0', '1'];
const TYPE_NAMES: &[&str] = &["全部", "清水", "有肉"];
const TYPE_KEYS: &[char; 3] = &['0', '1', '2'];
const REGION_NAMES: &[&str] = &["全部", "日漫", "韩漫", "国漫", "台漫"];
const REGION_KEYS: &[&str; 5] = &["0", "日漫", "韩漫", "国漫", "台漫"];
const VIP_NAMES: &[&str] = &["全部", "非会员可观看", "VIP 漫画"];
const VIP_KEYS: &[char; 3] = &['2', '0', '1'];

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

#[derive(Deserialize)]
struct ResultDto<T> {
    result: T,
}

struct ListPage<T> {
    last_page: bool,
    list: Vec<T>,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ListPage<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ListPageVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ListPageVisitor<T> {
            type Value = ListPage<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a list page object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut last_page = false;
                let mut list = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "lastPage" => last_page = map.next_value::<bool>()?,
                        "list" => list = Some(map.next_value::<Vec<T>>()?),
                        _ => {
                            let _: serde::de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(ListPage {
                    last_page,
                    list: list.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(ListPageVisitor(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
struct Manga {
    id: i64,
    title: String,
    #[serde(default, rename = "update_time")]
    update_time: Option<Value>,
    image: String,
    #[serde(rename = "auther")]
    author: String,
    #[serde(default)]
    desc: Option<String>,
    #[serde(rename = "mhstatus")]
    status: i32,
    keyword: String,
}

#[derive(Deserialize)]
struct Chapter {
    id: i64,
    title: String,
    #[serde(rename = "create_time")]
    create_time: String,
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn raw_query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if (0x21..=0x7e).contains(&byte) && !matches!(byte, b'"' | b'\'' | b'<' | b'>' | b'#') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn image_url(raw: &str) -> String {
    if raw.starts_with("http") {
        raw.to_owned()
    } else {
        format!("{IMAGE_HOST}{raw}")
    }
}

fn parse_date(value: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

fn format_epoch(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0).map_or_else(String::new, |date| {
        date.format("%Y-%m-%d %H:%M:%S").to_string()
    })
}

impl Manga {
    fn to_smanga(&self) -> SManga {
        let mut manga = SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            author: Some(self.author.clone()),
            genre: Some(self.keyword.replace(',', ", ")),
            status: match self.status {
                0 => STATUS_ONGOING,
                1 => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            },
            thumbnail_url: Some(image_url(&self.image)),
            ..SManga::default()
        };
        let Some(update_time) = &self.update_time else {
            manga.description = self.desc.as_ref().map(|desc| desc.trim().to_owned());
            return manga;
        };
        let time = match update_time {
            Value::String(text) => text.clone(),
            Value::Number(number) => format_epoch(number.as_i64().unwrap_or_default()),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => String::new(),
        };
        let description = self
            .desc
            .as_ref()
            .map_or_else(|| "null".to_owned(), |desc| desc.trim().to_owned());
        manga.description = Some(format!("更新时间：{time}\n\n{description}"));
        manga.initialized = true;
        manga
    }
}

impl Chapter {
    fn to_chapter(&self) -> SChapter {
        SChapter {
            url: format!("/home/book/capter/id/{}", self.id),
            name: self.title.trim().to_owned(),
            date_upload: parse_date(&self.create_time),
            ..SChapter::default()
        }
    }
}

fn parse_filters(page: i32, changes: &[FilterChange]) -> String {
    let mut status = STATUS_KEYS[0];
    let mut manga_type = TYPE_KEYS[0];
    let mut region = REGION_KEYS[0];
    let genre = "0";
    let mut vip = VIP_KEYS[0];
    for change in changes {
        let state = usize::try_from(change.select_state.unwrap_or_default()).unwrap_or(0);
        match change.position {
            1 => status = STATUS_KEYS.get(state).copied().unwrap_or(status),
            2 => manga_type = TYPE_KEYS.get(state).copied().unwrap_or(manga_type),
            3 => region = REGION_KEYS.get(state).copied().unwrap_or(region),
            5 => vip = VIP_KEYS.get(state).copied().unwrap_or(vip),
            _ => {}
        }
    }
    let tags = match (region, genre) {
        ("0", "0") => "0".to_owned(),
        ("0", genre) => genre.to_owned(),
        (region, "0") => region.to_owned(),
        (region, genre) => format!("{region}+{genre}"),
    };
    format!("1-{tags}-{status}-1-{page}-{manga_type}-1-{vip}")
}

fn parse_parts_count(document: &Html) -> Result<Option<i32>, SourceError> {
    let script_selector = parse_selector("script")?;
    let Some(script) = document.select(&script_selector).find(|script| {
        let text = jsoup_text(*script);
        text.contains("firstMergeImg") && text.contains("imageData")
    }) else {
        return Ok(None);
    };
    let data: String = script.text().collect();
    let data = data
        .split("var scrollTop")
        .next()
        .unwrap_or_default()
        .rsplit("var randomClass = ")
        .next()
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    Ok(data.rsplit(' ').next().and_then(|value| value.parse().ok()))
}

fn page_images(document: &Html) -> Result<Vec<String>, SourceError> {
    let Some(section) = document.select(&parse_selector("section")?).next() else {
        return Ok(Vec::new());
    };
    let container_selector = parse_selector(".reader-cartoon-image")?;
    let containers = section.select(&container_selector);
    let mut urls = Vec::new();
    let mut empty = true;
    for container in containers {
        empty = false;
        let Some(image) = container
            .children()
            .filter_map(ElementRef::wrap)
            .find(|child| child.value().name() == "img")
        else {
            continue;
        };
        let src = image.value().attr("src").unwrap_or_default();
        if !src.ends_with("load.png") {
            continue;
        }
        let original = image.value().attr("data-original").unwrap_or_default();
        urls.push(image_url(original.trim()));
    }
    if empty {
        for image in section.select(&parse_selector("img")?) {
            let src = image
                .value()
                .attr("src")
                .unwrap_or_default()
                .trim()
                .to_owned();
            if src
                .rsplit_once('.')
                .is_some_and(|(_, extension)| extension == "gif")
            {
                continue;
            }
            urls.push(image_url(&src));
        }
    }
    Ok(urls)
}

pub struct BoyLove {
    info: SourceInfo,
    net: Net,
    mirror: Mutex<usize>,
}

impl BoyLove {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "香香腐宅".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("香香腐宅 ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            mirror: Mutex::new(0),
        }
    }

    fn base_url(&self) -> &'static str {
        let index = self
            .mirror
            .lock()
            .map_or(0, |guard| *guard)
            .min(MIRRORS.len() - 1);
        MIRRORS.get(index).map_or(DEFAULT_BASE_URL, |(_, url)| *url)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let index = self
            .mirror
            .lock()
            .map_or(0, |guard| *guard)
            .min(MIRRORS.len() - 1);
        vec![Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some("镜像站点".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(index.to_string()),
            default: Some("0".to_owned()),
            entries: MIRRORS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|value| value.to_string()).collect(),
        }]
    }

    fn text_search_url(&self, page: i32, query: &str) -> String {
        format!(
            "{}/home/api/searchk?keyword={}&type=1&pageNo={page}",
            self.base_url(),
            raw_query_encode(query)
        )
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn parse_manga_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let dto: ResultDto<ListPage<Manga>> = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: dto.result.list.iter().map(Manga::to_smanga).collect(),
            has_next_page: !dto.result.last_page,
        })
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

#[async_trait]
impl Source for BoyLove {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "分类筛选（搜索文本时无效）".to_owned(),
            },
            Filter::Select {
                name: "状态".to_owned(),
                values: STATUS_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "类型".to_owned(),
                values: TYPE_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "地区".to_owned(),
                values: REGION_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Header {
                name: VIP_HEADER.to_owned(),
            },
            Filter::Select {
                name: "漫画权限".to_owned(),
                values: VIP_NAMES.iter().map(|name| (*name).to_owned()).collect(),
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
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.mirror.lock()
        {
            *guard = text.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/home/api/getpage/tp/1-topestmh-{}",
            self.base_url(),
            page - 1
        );
        self.parse_manga_page(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/home/Api/getDailyUpdate.html?widx=4&page={}&limit=10",
            self.base_url(),
            page - 1
        );
        let dto: ResultDto<Vec<Manga>> = self.get_json(&url).await?;
        let mangas: Vec<SManga> = dto.result.iter().map(Manga::to_smanga).collect();
        let has_next_page = mangas.len() >= 10;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            format!(
                "{}/home/api/cate/tp/{}",
                self.base_url(),
                parse_filters(page, filters)
            )
        } else {
            self.text_search_url(page, query)
        };
        self.parse_manga_page(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let id = manga
                .url
                .parse::<i64>()
                .map_err(|error| SourceError::Other(format!("NumberFormatException: {error}")))?;
            let url = self.text_search_url(1, manga.title.as_deref().unwrap_or_default());
            let dto: ResultDto<ListPage<Manga>> = self.get_json(&url).await?;
            dto.result
                .list
                .iter()
                .find(|entry| entry.id == id)
                .map(Manga::to_smanga)
                .ok_or_else(|| SourceError::Other("NoSuchElementException".to_owned()))?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            let url = format!("{}/home/api/chapter_list/tp/{}", self.base_url(), manga.url);
            let dto: ResultDto<ListPage<Chapter>> = self.get_json(&url).await?;
            let mut chapters: Vec<SChapter> =
                dto.result.list.iter().map(Chapter::to_chapter).collect();
            chapters.reverse();
            chapters
        } else {
            chapters
        };
        let mut details = details;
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
        Ok((
            manga.map(|manga| format!("{}/home/book/index/id/{}", self.base_url(), manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{}{}", self.base_url(), chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if let Some(index) = chapter.url.find(':') {
            let tail = &chapter.url[index + 1..];
            if tail.is_empty() {
                return Ok(Vec::new());
            }
            return Ok(tail
                .split(',')
                .enumerate()
                .map(|(position, url)| Page {
                    index: i32::try_from(position).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url(url)),
                    music_key: None,
                })
                .collect());
        }
        let response = self
            .net
            .send(Request::get(format!("{}{}", self.base_url(), chapter.url)))
            .await?
            .success()?;
        let document = Html::parse_document(&response.text());
        let images = page_images(&document)?;
        let parts = parse_parts_count(&document)?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, url)| {
                let url = match parts {
                    Some(parts) => {
                        let separator = if url.contains('?') { '&' } else { '?' };
                        format!("{url}{separator}{PARTS_COUNT_PARAM}={parts}")
                    }
                    None => url,
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                }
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
        let (url, parts) = split_parts(&url)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let fetched = match parts {
            Some(parts) => Fetched {
                content_type: "image/jpeg".to_owned(),
                body: descramble::descramble(&response.body, parts)?,
            },
            None => response.into_fetched(),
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

fn split_parts(raw: &str) -> Result<(String, Option<u32>), SourceError> {
    let mut parsed =
        Url::parse(raw).map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    let parts = parsed
        .query_pairs()
        .find(|(key, _)| key == PARTS_COUNT_PARAM)
        .and_then(|(_, value)| value.parse::<u32>().ok());
    if parts.is_none() {
        return Ok((raw.to_owned(), None));
    }
    let remaining: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(key, _)| key != PARTS_COUNT_PARAM)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    parsed.set_query(None);
    if !remaining.is_empty() {
        parsed.query_pairs_mut().extend_pairs(remaining);
    }
    Ok((parsed.to_string(), parts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn builds_the_category_tag_string() {
        assert_eq!(parse_filters(1, &[]), "1-0-2-1-1-0-1-2");
        assert_eq!(parse_filters(1, &[select(1, 1)]), "1-0-0-1-1-0-1-2");
        assert_eq!(parse_filters(2, &[select(1, 2)]), "1-0-1-1-2-0-1-2");
        assert_eq!(parse_filters(1, &[select(2, 2)]), "1-0-2-1-1-2-1-2");
        assert_eq!(parse_filters(1, &[select(3, 2)]), "1-韩漫-2-1-1-0-1-2");
        assert_eq!(parse_filters(1, &[select(5, 1)]), "1-0-2-1-1-0-1-0");
    }

    #[test]
    fn resolves_relative_image_paths() {
        assert_eq!(image_url("/a/b.webp"), "https://blcnimghost2.cc/a/b.webp");
        assert_eq!(
            image_url("https://img.boylove.cc/a.webp"),
            "https://img.boylove.cc/a.webp"
        );
    }

    #[test]
    fn parses_chapter_dates_as_utc() {
        assert_eq!(parse_date("2026-12-03 16:38:34"), 1_796_315_914_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn strips_the_unscramble_parameter() {
        let (url, parts) =
            split_parts("https://img.boylove.cc/a.webp?w=650_779&scrambled_parts_count=13")
                .expect("split");
        assert_eq!(parts, Some(13));
        assert_eq!(url, "https://img.boylove.cc/a.webp?w=650_779");
        let (url, parts) = split_parts("https://img.boylove.cc/a.webp").expect("split");
        assert_eq!(parts, None);
        assert_eq!(url, "https://img.boylove.cc/a.webp");
    }
}
