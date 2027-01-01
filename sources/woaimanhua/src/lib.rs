mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::{alt_title_list, escape_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.woimh.com";
const SOURCE_ID: i64 = 6_607_897_191_572_493_531;
const LATEST: &str = "last";
const ALL_TAGS: &str = "全部";
const ALL_AREAS: &str = "-1";
const SHANGHAI_OFFSET_MS: i64 = 8 * 60 * 60 * 1000;

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;

const TAGS: &[&str] = &[
    "全部",
    "恋爱",
    "古风",
    "校园",
    "奇幻",
    "大女主",
    "治愈",
    "穿越",
    "励志",
    "爆笑",
    "萌系",
    "玄幻",
    "日常",
    "都市",
    "彩虹",
    "灵异",
    "悬疑",
    "少年",
];

const AREAS: &[(&str, &str)] = &[
    ("全部", "-1"),
    ("国产漫画", "1"),
    ("日本漫画", "2"),
    ("韩国漫画", "3"),
    ("欧美漫画", "5"),
    ("其他漫画", "7"),
    ("日韩小说", "8"),
];

const STATUSES: &[(&str, &str)] = &[
    ("全部", "-1"),
    ("最新", LATEST),
    ("连载中", "0"),
    ("已完结", "1"),
];

pub struct Woaimanhua {
    info: SourceInfo,
    net: Net,
}

impl Woaimanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "我爱漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("我爱漫画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: Url) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn book_list(
        &self,
        page: i32,
        tag: &str,
        area: &str,
        status: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/booklist"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("tag", tag)
                .append_pair("area", area)
                .append_pair("end", if status == LATEST { "-1" } else { status });
            if status == LATEST {
                query.append_pair("last", "1");
            }
            query.append_pair("page", &page.to_string());
        }
        let (doc, base) = self.get_doc(url).await?;
        let item_selector = parse_selector("li")?;
        let cover_selector = parse_selector("div.manga-list-2-cover")?;
        let title_selector = parse_selector("p.manga-list-2-title")?;
        let link_selector = parse_selector("p.manga-list-2-title a")?;
        let image_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_selector) {
            if item.select(&cover_selector).next().is_none() {
                continue;
            }
            let Some(title_el) = item.select(&title_selector).next() else {
                return Err(SourceError::Other("missing .manga-list-2-title".to_owned()));
            };
            let Some(link) = item.select(&link_selector).next() else {
                return Err(SourceError::Other(
                    "missing .manga-list-2-title a".to_owned(),
                ));
            };
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(title_el)),
                thumbnail_url: item
                    .select(&image_selector)
                    .next()
                    .map(|image| abs_url(&base, image, "data-original"))
                    .filter(|url| !url.is_empty()),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: UNKNOWN_STATUS,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let next_selector = parse_selector("a.paginate-btn[title=下一页]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }

    fn link_manga(link: ElementRef<'_>, base: &Url, images: &Selector) -> SManga {
        SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: link.attr("title").map(str::to_owned),
            thumbnail_url: link
                .select(images)
                .next()
                .map(|image| abs_url(base, image, "data-original"))
                .filter(|url| !url.is_empty()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: UNKNOWN_STATUS,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn parse_date(text: &str) -> i64 {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map_or(0, |date| {
            date.and_utc().timestamp_millis() - SHANGHAI_OFFSET_MS
        })
}

fn info(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let block_selector = parse_selector("p.detail-main-info-author")?;
    let link_selector = parse_selector("a")?;
    let needle = label.to_lowercase();
    let value = doc
        .select(&block_selector)
        .find(|block| jsoup_text(*block).to_lowercase().contains(&needle))
        .and_then(|block| block.select(&link_selector).next())
        .map(jsoup_text);
    Ok(value.filter(|value| !value.is_empty() && value != "未知"))
}

fn details(doc: &Html, base: &Url, path: &str) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("p.detail-main-info-title")?;
    let Some(title_el) = doc.select(&title_selector).next() else {
        return Err(SourceError::Other(
            "missing p.detail-main-info-title".to_owned(),
        ));
    };
    let cover_selector = parse_selector("div.detail-main-cover img")?;
    let genre_selector = parse_selector("p.detail-main-info-class a")?;
    let status_selector = parse_selector("span.detail-list-title-1")?;
    let desc_selector = parse_selector("p.detail-desc")?;
    let mut genres: Vec<String> = info(doc, "地区")?.into_iter().collect();
    genres.extend(doc.select(&genre_selector).map(jsoup_text));
    let genre = if genres.is_empty() {
        None
    } else {
        Some(genres.join(", "))
    };
    let status = match doc
        .select(&status_selector)
        .next()
        .map(jsoup_text)
        .as_deref()
    {
        Some("连载中") => ONGOING_STATUS,
        Some("已完结") => COMPLETED_STATUS,
        _ => UNKNOWN_STATUS,
    };
    let mut sections = Vec::new();
    if let Some(text) = doc.select(&desc_selector).next().map(jsoup_text) {
        let escaped = escape_markdown(text.trim());
        if !escaped.is_empty() {
            sections.push(escaped);
        }
    }
    if let Some(alt) = info(doc, "别名")?
        && let Some(list) = alt_title_list(&[alt])
    {
        sections.push(list);
    }
    Ok(SManga {
        url: path.to_owned(),
        title: Some(jsoup_text(title_el)),
        thumbnail_url: doc
            .select(&cover_selector)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|url| !url.is_empty()),
        artist: None,
        author: info(doc, "作者")?,
        alt_titles: info(doc, "别名")?.into_iter().collect(),
        description: if sections.is_empty() {
            None
        } else {
            Some(sections.join("\n\n"))
        },
        genre,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let date_selector = parse_selector("span.detail-list-title-3")?;
    let updated = doc
        .select(&date_selector)
        .next()
        .map(jsoup_text)
        .map_or(0, |text| {
            parse_date(text.strip_suffix("更新").unwrap_or(&text))
        });
    let item_selector = parse_selector("li")?;
    let link_selector = parse_selector("a.chapteritem")?;
    let lock_selector = parse_selector("img.detail-list-3-info-right")?;
    let mut items: Vec<ElementRef<'_>> = doc
        .select(&item_selector)
        .filter(|item| item.select(&link_selector).next().is_some())
        .collect();
    items.reverse();
    let mut parsed = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let Some(link) = item.select(&link_selector).next() else {
            continue;
        };
        let title = jsoup_text(link);
        let locked = item.select(&lock_selector).next().is_some();
        parsed.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            name: title,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: if index == 0 { updated } else { 0 },
            memo: if locked {
                Map::from_iter([("locked".into(), serde_json::Value::Bool(true))])
            } else {
                Map::new()
            },
            ..Default::default()
        });
    }
    Ok(parsed)
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn option_value<'a>(options: &[(&str, &'a str)], state: usize) -> &'a str {
    options
        .get(state)
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}

fn tag_value(filters: &[FilterChange]) -> String {
    let state = select_state(filters, 1);
    TAGS.get(state).map_or(ALL_TAGS, |tag| *tag).to_owned()
}

#[async_trait]
impl Source for Woaimanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "关键词搜索时不使用筛选".to_owned(),
            },
            Filter::Select {
                name: "题材".to_owned(),
                values: TAGS.iter().map(|tag| (*tag).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "地区".to_owned(),
                values: AREAS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "进度".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/rank"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let (doc, base) = self.get_doc(url).await?;
        let link_selector = parse_selector("#rankList_2 > a")?;
        let images = parse_selector("img")?;
        let mangas = doc
            .select(&link_selector)
            .map(|link| Self::link_manga(link, &base, &images))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.book_list(page, ALL_TAGS, ALL_AREAS, LATEST).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/search"))
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
            url.query_pairs_mut().append_pair("keyword", query.trim());
            let (doc, base) = self.get_doc(url).await?;
            let link_selector = parse_selector("ul.book-list div.book-list-cover a")?;
            let images = parse_selector("img")?;
            let mangas = doc
                .select(&link_selector)
                .map(|link| Self::link_manga(link, &base, &images))
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let tag = tag_value(filters);
        let area = option_value(AREAS, select_state(filters, 2));
        let status = option_value(STATUSES, select_state(filters, 3));
        self.book_list(page, &tag, area, status).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}{}", manga.url))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let (doc, base) = self.get_doc(url).await?;
        let mut details = details(&doc, &base, &manga.url)?;
        details.initialized = true;
        let chapters = chapters(&doc, &base)?;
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter
            .memo
            .get("locked")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            || chapter.content_access == ext_common::api::ContentAccess::Locked
            || chapter.name.starts_with("🔒")
        {
            return Ok(Vec::new());
        }
        let url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let (doc, base) = self.get_doc(url).await?;
        let selector = parse_selector("div.readForm img")?;
        let pages = doc
            .select(&selector)
            .map(|image| abs_url(&base, image, "src"))
            .map(|src| match Url::parse(&src) {
                Ok(mut url) => url
                    .set_scheme("https")
                    .map_or_else(|()| src.clone(), |()| url.to_string()),
                Err(_) => src,
            })
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect();
        Ok(pages)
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    use super::*;

    #[test]
    fn parses_dates_at_the_start_of_the_day_in_shanghai() {
        assert_eq!(parse_date("2020-09-08"), 1_599_494_400_000);
        assert_eq!(parse_date("nope"), 0);
    }
}
