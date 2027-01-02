mod html;
mod js;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, attr_text, base_url_of, first_text, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://m.ac.qq.com";
const DESKTOP_URL: &str = "https://ac.qq.com";
const SOURCE_ID: i64 = 6_353_436_350_537_369_479;
const DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/139.0.0.0 Safari/537.36";
const MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const SORT_OPTIONS: [(&str, &str); 2] = [("热门人气", "hot/"), ("更新时间", "time/")];
const VIP_OPTIONS: [(&str, &str); 3] = [("全部", ""), ("付费", "vip/2/"), ("免费", "vip/1/")];
const STATUS_OPTIONS: [(&str, &str); 3] = [
    ("全部", ""),
    ("连载中", "finish/1/"),
    ("已完结", "finish/2/"),
];
const GENRE_OPTIONS: [(&str, &str); 17] = [
    ("全部", ""),
    ("恋爱", "105"),
    ("玄幻", "101"),
    ("异能", "103"),
    ("恐怖", "110"),
    ("剧情", "106"),
    ("科幻", "108"),
    ("悬疑", "112"),
    ("奇幻", "102"),
    ("冒险", "104"),
    ("犯罪", "111"),
    ("动作", "109"),
    ("日常", "113"),
    ("竞技", "114"),
    ("武侠", "115"),
    ("历史", "116"),
    ("战争", "117"),
];

#[derive(Deserialize)]
struct ChapterData {
    chapter: ChapterInfo,
    picture: Vec<PageInfo>,
}

#[derive(Deserialize)]
struct ChapterInfo {
    #[serde(rename = "canRead")]
    can_read: bool,
}

#[derive(Deserialize)]
struct PageInfo {
    url: String,
}

pub struct TencentComics {
    info: SourceInfo,
    net: Net,
}

fn option_value(state: usize, options: &[(&'static str, &'static str)]) -> &'static str {
    options.get(state).map_or("", |(_, value)| *value)
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn filter_search_url(page: i32, filters: &[FilterChange]) -> String {
    let genre = option_value(select_state(filters, 4), &GENRE_OPTIONS);
    let status = option_value(select_state(filters, 3), &STATUS_OPTIONS);
    let popularity = option_value(select_state(filters, 1), &SORT_OPTIONS);
    let vip = option_value(select_state(filters, 2), &VIP_OPTIONS);
    let genre = if genre.is_empty() {
        String::new()
    } else {
        format!("theme/{genre}/")
    };
    format!("{DESKTOP_URL}/Comic/all/{genre}{status}search/{popularity}{vip}page/{page}")
}

impl TencentComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("腾讯动漫 ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "腾讯动漫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let request = Request::get(url).header("User-Agent", DESKTOP_UA);
        let response = self.net.send(request).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn send_with_ua(&self, url: &str, agent: &str) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("User-Agent", agent))
            .await?
            .success()
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn parse_popular_page(doc: &Html) -> Result<MangasPage, SourceError> {
        let item_selector = parse_selector("ul.ret-search-list.clearfix > li")?;
        let mangas: Vec<SManga> = doc
            .select(&item_selector)
            .filter_map(|item| parse_popular_element(item).ok().flatten())
            .collect();
        let has_next_page = mangas.len() == 12;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
        let status_text = first_text(doc, "label.works-intro-status")?;
        let status = match status_text.as_str() {
            "连载中" | "連載中" => 1,
            "已完结" | "已完結" => 2,
            _ => 0,
        };
        Ok(SManga {
            thumbnail_url: Some(
                doc.select(&parse_selector("div.works-cover.ui-left > a > img")?)
                    .next()
                    .map_or_else(String::new, |image| attr_text(image, "src")),
            ),
            title: Some(first_text(doc, ".works-intro-title > strong")?),
            description: Some(first_text(doc, "p.works-intro-short")?),
            author: Some(first_text(doc, "p.works-intro-digi > span > em")?),
            status,
            initialized: true,
            ..SManga::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let item_selector = parse_selector(".chapter-page-all .works-chapter-item")?;
        let link_selector = parse_selector("a")?;
        let lock_selector = parse_selector(".ui-icon-pay")?;
        let mut chapters = Vec::new();
        for item in doc.select(&item_selector) {
            let Some(link) = item.select(&link_selector).next() else {
                continue;
            };
            let locked = item.select(&lock_selector).next().is_some();
            let lock = if locked { "🔒 " } else { "" };
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: format!("{lock}{}", jsoup_text(item)),
                ..SChapter::default()
            });
        }
        chapters.reverse();
        Ok(chapters)
    }
}

fn strip_domain(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

fn parse_popular_element(item: scraper::ElementRef<'_>) -> Result<Option<SManga>, SourceError> {
    let link_selector = parse_selector("div > a")?;
    let Some(link) = item.select(&link_selector).next() else {
        return Ok(None);
    };
    let href = attr_text(link, "href");
    let url = format!(
        "/comic/index/{}",
        href.split_once("/Comic/comicInfo/")
            .map_or(href.as_str(), |(_, rest)| rest)
    );
    let thumbnail_url = Some(
        item.select(&parse_selector("div > a > img")?)
            .next()
            .map_or_else(String::new, |image| attr_text(image, "data-original")),
    );
    Ok(Some(SManga {
        url,
        title: Some(attr_text(link, "title")),
        thumbnail_url,
        author: Some(first_text_of(item, "div > p.ret-works-author")?),
        description: Some(first_text_of(item, "div > p.ret-works-decs")?),
        ..SManga::default()
    }))
}

fn first_text_of(item: scraper::ElementRef<'_>, css: &str) -> Result<String, SourceError> {
    Ok(item
        .select(&parse_selector(css)?)
        .next()
        .map_or_else(String::new, jsoup_text))
}

fn parse_search_element(item: scraper::ElementRef<'_>) -> Result<SManga, SourceError> {
    let url = attr_text(item, "href");
    Ok(SManga {
        url,
        title: Some(first_text_of(item, "div > strong")?),
        thumbnail_url: Some(
            item.select(&parse_selector("div > img")?)
                .next()
                .map_or_else(String::new, |image| attr_text(image, "src")),
        ),
        description: Some(first_text_of(item, "div > small.comic-desc")?),
        genres: first_text_of(item, "div > small.comic-tag")?
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        ..SManga::default()
    })
}

#[async_trait]
impl Source for TencentComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "注意：不影響按標題搜索".to_owned(),
            },
            Filter::Select {
                name: "热门人气/更新时间".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "属性".to_owned(),
                values: VIP_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "进度".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "标签".to_owned(),
                values: GENRE_OPTIONS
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{DESKTOP_URL}/Comic/all/search/hot/page/{page}");
        let (doc, _base) = self.get_doc(&url).await?;
        Self::parse_popular_page(&doc)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{DESKTOP_URL}/Comic/all/search/time/page/{page}");
        let (doc, _base) = self.get_doc(&url).await?;
        Self::parse_popular_page(&doc)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let response = if query.is_empty() {
            self.send_with_ua(&filter_search_url(page, filters), DESKTOP_UA)
                .await?
        } else {
            self.send_with_ua(
                &format!("{BASE_URL}/search/result?word={query}&page={page}"),
                MOBILE_UA,
            )
            .await?
        };
        let request_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let is_mobile = request_url.contains("m.ac.qq.com");
        if is_mobile {
            let item_selector = parse_selector("ul > li.comic-item > a")?;
            let mut mangas = Vec::new();
            for item in doc.select(&item_selector) {
                mangas.push(parse_search_element(item)?);
            }
            let has_next_page = mangas.len() == 10;
            Ok(MangasPage {
                mangas,
                has_next_page,
            })
        } else {
            Self::parse_popular_page(&doc)
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        previous: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga
            .url
            .split_once("/index/")
            .map_or(manga.url.as_str(), |(_, rest)| rest);
        let url = format!("{DESKTOP_URL}/Comic/comicInfo/{id}");
        let (doc, base) = self.get_doc(&url).await?;
        let details = if fetch_details {
            let mut details = Self::parse_details(&doc)?;
            details.url = manga.url;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            Self::parse_chapters(&doc, &base)?
        } else {
            previous
        };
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{DESKTOP_URL}{}", chapter.url))
                    .header("User-Agent", DESKTOP_UA),
            )
            .await?
            .success()?;
        let html = response.text();
        let decoded = js::decode_data(&html)?;
        let bytes = STANDARD
            .decode(decoded.trim())
            .map_err(|error| SourceError::Other(format!("invalid chapter data: {error}")))?;
        let json = String::from_utf8(bytes)
            .map_err(|error| SourceError::Other(format!("invalid chapter text: {error}")))?;
        let data: ChapterData = serde_json::from_str(&json)
            .map_err(|error| SourceError::Other(format!("invalid chapter json: {error}")))?;
        if !data.chapter.can_read {
            return Err(SourceError::Other("[此章节为付费内容]".to_owned()));
        }
        Ok(data
            .picture
            .into_iter()
            .enumerate()
            .map(|(index, info)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(info.url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
