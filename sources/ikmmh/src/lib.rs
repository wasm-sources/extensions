#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ymcdnyfqdapp.ikmmh.com";
const SOURCE_ID: i64 = 1_793_919_771_803_569_726;
const MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";
const PAGE_SIZE: usize = 48;
const LATEST_MAX_PAGES: i32 = 7;
const MAX_PAGES: usize = 1000;
const FILTER_HEADER: &str = "分类/题材/状态筛选（应用于分类浏览）";

const AREAS: &[(&str, &str); 5] = &[
    ("9", "全部"),
    ("1", "日漫"),
    ("4", "国漫"),
    ("5", "韩漫"),
    ("6", "未分类"),
];

const STATUSES: &[(&str, &str); 3] = &[("3", "全部"), ("1", "连载中"), ("4", "已完结")];

const TAGS: &[&str; 40] = &[
    "全部",
    "长条",
    "大女主",
    "百合",
    "耽美",
    "纯爱",
    "後宫",
    "韩漫",
    "奇幻",
    "轻小说",
    "生活",
    "悬疑",
    "格斗",
    "搞笑",
    "伪娘",
    "竞技",
    "职场",
    "萌系",
    "冒险",
    "治愈",
    "都市",
    "霸总",
    "神鬼",
    "侦探",
    "爱情",
    "古风",
    "欢乐向",
    "科幻",
    "穿越",
    "性转换",
    "校园",
    "美食",
    "剧情",
    "热血",
    "节操",
    "励志",
    "异世界",
    "历史",
    "战争",
    "恐怖",
];

pub struct Ikmmh {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    session: Mutex<Option<String>>,
}

impl Ikmmh {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "爱看漫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("爱看漫 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            session: Mutex::new(None),
        }
    }

    fn session_cookie(&self) -> Option<String> {
        self.session.lock().ok().and_then(|session| session.clone())
    }

    fn request(&self, url: String) -> Request {
        let mut request = Request::get(url)
            .header("User-Agent", MOBILE_UA)
            .header("Accept-Language", "zh-CN,zh;q=0.9");
        if let Some(cookie) = self.session_cookie() {
            request = request.header("Cookie", cookie);
        }
        request
    }

    fn post_request(&self, url: String, body: Vec<u8>) -> Request {
        let mut request = Request::post(url, body)
            .header("User-Agent", MOBILE_UA)
            .header("Accept-Language", "zh-CN,zh;q=0.9")
            .header("Content-Type", "application/x-www-form-urlencoded");
        if let Some(cookie) = self.session_cookie() {
            request = request.header("Cookie", cookie);
        }
        request
    }

    fn remember_session(&self, response: &Response) {
        let cookie = response
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, value)| value)
            .find(|value| value.starts_with("PHPSESSID="))
            .map(|value| value.split(';').next().unwrap_or(value).to_owned());
        if let Some(cookie) = cookie
            && let Ok(mut session) = self.session.lock()
        {
            *session = Some(cookie);
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let response = self.net.send(request).await?;
        self.remember_session(&response);
        response.success()
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.send(self.request(url)).await?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn warmup_session(&self) {
        if self.session_cookie().is_some() {
            return;
        }
        let request = self.request(format!("{BASE_URL}/"));
        if let Ok(response) = self.net.send(request).await {
            self.remember_session(&response);
        }
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .send(self.request(url.to_owned()))
            .await?
            .into_fetched())
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn parse_list(base: &Url, doc: &Html) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector("li.item.comic-item")?;
    let link_sel = parse_selector("a[href]")?;
    let title_sel = parse_selector("p.title")?;
    let image_sel = parse_selector("img.img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let url = link.attr("href").unwrap_or("").to_owned();
        let title = item.select(&title_sel).next().map_or_else(
            || {
                link.attr("title")
                    .unwrap_or("")
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .to_owned()
            },
            jsoup_text,
        );
        let thumbnail_url = item
            .select(&image_sel)
            .next()
            .map(|img| abs_url(base, img, "src"));
        mangas.push(SManga {
            url,
            title: Some(title),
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
        });
    }
    Ok(mangas)
}

fn has_next_item_page(doc: &Html) -> Result<bool, SourceError> {
    let item_sel = parse_selector("li.item.comic-item")?;
    Ok(doc.select(&item_sel).count() == PAGE_SIZE)
}

fn meta_content(doc: &Html, property: &str) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(&format!("meta[property=\"{property}\"]"))?;
    Ok(doc
        .select(&sel)
        .next()
        .and_then(|meta| meta.attr("content"))
        .map(str::to_owned))
}

fn parse_details(manga: &SManga, doc: &Html) -> Result<SManga, SourceError> {
    let title = meta_content(doc, "og:title")?.or_else(|| manga.title.clone());
    let thumbnail_url = meta_content(doc, "og:image")?;
    let desc_sel = parse_selector("#js_desc_content")?;
    let description = doc
        .select(&desc_sel)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    let genres: Vec<String> = meta_content(doc, "og:novel:category")?.map_or_default(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect()
    });
    let author = meta_content(doc, "og:novel:author")?.map(|value| value.replace("\\,", ","));
    let status = match meta_content(doc, "og:novel:status")?
        .as_deref()
        .map(str::trim)
    {
        Some("完结") => 2,
        Some("连载") => 1,
        _ => 0,
    };
    Ok(SManga {
        url: manga.url.clone(),
        title,
        thumbnail_url,
        artist: author.clone(),
        author,
        description,
        genres,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

#[derive(Deserialize)]
struct ChapterListDto {
    #[serde(default)]
    length: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    num: Option<f64>,
    url: String,
    name: String,
    #[serde(default)]
    stime: Option<String>,
}

#[derive(Deserialize)]
struct PicsDto {
    #[serde(default)]
    data: PicsData,
}

#[derive(Default, Deserialize)]
struct PicsData {
    #[serde(default)]
    pic: Vec<PicDto>,
    #[serde(default)]
    total: i64,
}

#[derive(Deserialize)]
struct PicDto {
    pic: String,
}

fn parse_chapter_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Some(tz) = FixedOffset::east_opt(8 * 3600) else {
        return 0;
    };
    NaiveDate::parse_from_str(text.trim(), "%Y/%m/%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| tz.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "chapter counts stay far below the f32 exact integer range"
)]
fn chapters_from(dto: &ChapterListDto) -> Vec<SChapter> {
    let total = dto.length.len();
    dto.length
        .iter()
        .enumerate()
        .map(|(index, chapter)| SChapter {
            url: chapter.url.clone(),
            name: chapter.name.clone(),
            number: Some(chapter.num.map_or_else(
                || (total - index).to_string(),
                ext_common::metadata::chapter_number_string,
            )),
            chapter_number: chapter.num.map_or((total - index) as f32, |n| n as f32),
            scanlator: None,
            date_upload: parse_chapter_date(chapter.stime.as_deref()),
            memo: Map::new(),
            ..Default::default()
        })
        .collect()
}

fn book_id(manga_url: &str) -> &str {
    manga_url
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
}

fn chapter_ids(chapter_url: &str) -> Result<(String, String), SourceError> {
    let parts: Vec<&str> = chapter_url.trim_matches('/').split('/').collect();
    if parts.len() != 3 || *parts.first().ok_or(SourceError::NotFound)? != "chapter" {
        return Err(SourceError::Other(format!(
            "Unexpected chapter URL: {chapter_url}"
        )));
    }
    Ok((
        (*parts.get(1).ok_or(SourceError::NotFound)?).to_owned(),
        parts
            .get(2)
            .ok_or(SourceError::NotFound)?
            .split('.')
            .next()
            .unwrap_or("")
            .to_owned(),
    ))
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: FILTER_HEADER.to_owned(),
        },
        Filter::Select {
            name: "地区".to_owned(),
            values: AREAS.iter().map(|(_, name)| (*name).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "题材".to_owned(),
            values: TAGS.iter().map(|tag| (*tag).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "状态".to_owned(),
            values: STATUSES
                .iter()
                .map(|(_, name)| (*name).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

fn browse_selection(changes: &[FilterChange]) -> (&'static str, &'static str, &'static str) {
    let mut area = AREAS[0].0;
    let mut tag = TAGS[0];
    let mut status = "3";
    for change in changes {
        match change.position {
            1 => {
                if let Ok(state) = usize::try_from(change.select_state.unwrap_or(0))
                    && let Some((value, _)) = AREAS.get(state)
                {
                    area = value;
                }
            }
            2 => {
                if let Ok(state) = usize::try_from(change.select_state.unwrap_or(0))
                    && let Some(value) = TAGS.get(state)
                {
                    tag = value;
                }
            }
            3 => {
                if let Ok(state) = usize::try_from(change.select_state.unwrap_or(0))
                    && let Some((value, _)) = STATUSES.get(state)
                {
                    status = value;
                }
            }
            _ => {}
        }
    }
    (area, tag, status)
}

fn booklists_url(area: &str, tag: &str, status: &str, page: i32) -> String {
    format!(
        "{BASE_URL}/booklists/{area}/{}/{status}/{page}.html",
        encode(tag)
    )
}

#[async_trait]
impl Source for Ikmmh {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        self.warmup_session().await;
        let url = booklists_url("9", "全部", "3", page);
        let doc = self.get_doc(url.clone()).await?;
        let base = doc_base_url(&url)?;
        let mangas = parse_list(&base, &doc)?;
        let has_next_page = has_next_item_page(&doc)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.warmup_session().await;
        let url = format!("{BASE_URL}/update/{page}.html");
        let doc = self.get_doc(url.clone()).await?;
        let base = doc_base_url(&url)?;
        let mangas = parse_list(&base, &doc)?;
        Ok(MangasPage {
            mangas,
            has_next_page: page < LATEST_MAX_PAGES,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.warmup_session().await;
        if !query.trim().is_empty() {
            let url = format!("{BASE_URL}/search?searchkey={}", encode(query));
            let doc = self.get_doc(url.clone()).await?;
            let base = doc_base_url(&url)?;
            return Ok(MangasPage {
                mangas: parse_list(&base, &doc)?,
                has_next_page: false,
            });
        }
        let (area, tag, status) = browse_selection(filters);
        let url = booklists_url(area, tag, status, page);
        let doc = self.get_doc(url.clone()).await?;
        let base = doc_base_url(&url)?;
        let mangas = parse_list(&base, &doc)?;
        let has_next_page = has_next_item_page(&doc)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            self.warmup_session().await;
            let doc = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
            parse_details(&manga, &doc)?
        } else {
            manga.clone()
        };
        details.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.fetch_chapter_list(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (aid, cid) = chapter_ids(&chapter.url)?;
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let chapter_response = self.send(self.request(chapter_url.clone())).await?;
        let ctok = chapter_response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("x-mk-ctok"))
            .map(|(_, value)| value.clone())
            .ok_or_else(|| SourceError::Other("未获取到章节令牌，请重试".to_owned()))?;
        let mut pages: Vec<Page> = Vec::new();
        let mut offset: i64 = 0;
        while pages.len() < MAX_PAGES {
            let body = format!(
                "id={cid}&aid={aid}&offset={offset}&limit=10&ctok={}",
                encode(&ctok)
            );
            let response = self
                .send(
                    self.post_request(format!("{BASE_URL}/api/comic/read/pics"), body.into_bytes())
                        .header("Referer", &chapter_url),
                )
                .await?;
            let parsed: PicsDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("pics: {error}")))?;
            let batch = parsed.data.pic;
            if batch.is_empty() {
                break;
            }
            for pic in &batch {
                pages.push(Page {
                    index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(pic.pic.clone()),
                    music_key: None,
                });
            }
            offset += i64::try_from(batch.len()).unwrap_or(i64::MAX);
            if parsed.data.total > 0 && offset >= parsed.data.total {
                break;
            }
        }
        Ok(pages)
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

impl Ikmmh {
    async fn fetch_chapter_list(&self, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
        let id = book_id(manga_url);
        let url = format!(
            "{BASE_URL}/api/comic/zyz/chapters?ph=1&tempid=3&zpid={id}&page=0&line=48&orderby=desc"
        );
        let response = self.send(self.request(url)).await?;
        let body = response.text().replace("\\,", ",");
        let dto: ChapterListDto = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("chapters: {error}")))?;
        Ok(chapters_from(&dto))
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Datelike, Timelike};

    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = Ikmmh::new("zh", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "爱看漫 (ZH)");
        assert_eq!(source.info().name, "爱看漫");
    }

    #[test]
    fn list_urls_encode_the_tag() {
        assert_eq!(
            booklists_url("9", "全部", "3", 1),
            "https://ymcdnyfqdapp.ikmmh.com/booklists/9/%E5%85%A8%E9%83%A8/3/1.html"
        );
    }

    #[test]
    fn chapter_urls_split_into_ids() {
        let (aid, cid) = chapter_ids("/chapter/71185/2372043.html").unwrap();
        assert_eq!(aid, "71185");
        assert_eq!(cid, "2372043");
        assert!(chapter_ids("/book/71185/").is_err());
    }

    #[test]
    fn chapter_numbers_count_down_from_the_total() {
        let dto = ChapterListDto {
            length: vec![
                ChapterDto {
                    url: "/chapter/1/3.html".to_owned(),
                    name: "3".to_owned(),
                    num: Some(2.5),
                    stime: Some("2026/12/06".to_owned()),
                },
                ChapterDto {
                    url: "/chapter/1/2.html".to_owned(),
                    name: "2".to_owned(),
                    num: None,
                    stime: None,
                },
            ],
        };
        let chapters = chapters_from(&dto);
        assert_eq!(chapters.first().unwrap().number.as_deref(), Some("2.5"));
        assert_eq!(chapters.first().unwrap().chapter_number, 2.5);
        assert_eq!(chapters.get(1).unwrap().chapter_number, 1.0);
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }

    #[test]
    fn chapter_dates_use_the_local_midnight() {
        let date = parse_chapter_date(Some("2026/12/06"));
        assert!(date > 0);
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        let local = tz.timestamp_millis_opt(date).single().unwrap();
        assert_eq!((local.hour(), local.minute()), (0, 0));
        assert_eq!(local.day(), 6);
    }

    #[test]
    fn browse_defaults_come_from_the_filters() {
        assert_eq!(browse_selection(&[]), ("9", "全部", "3"));
        let changes = [
            FilterChange {
                position: 1,
                select_state: Some(3),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                select_state: Some(2),
                ..FilterChange::default()
            },
        ];
        assert_eq!(browse_selection(&changes), ("5", "长条", "4"));
    }
}
