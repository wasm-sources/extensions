#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::{element_to_markdown, escape_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.kanman.com";
const SOURCE_ID: i64 = 3_710_922_009_941_786_183;
const PAGE_SIZE: i32 = 48;
const BUNDLE_SIZE: i32 = 4;
const LOCKED_MEMO: &str = "locked";
const SORT_FILTER_POSITION: i32 = 0;
const CATEGORY_FILTER_POSITION: i32 = 1;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;

const SORTS: &[(&str, &str)] = &[("人气", "click"), ("更新", "date"), ("收藏", "shoucang")];
const CATEGORIES: &[(&str, Option<&str>)] = &[
    ("全部", None),
    ("热血", Some("rexue")),
    ("冒险", Some("maoxian")),
    ("搞笑", Some("gaoxiao")),
    ("战争", Some("zhanzhen")),
    ("神魔", Some("shenmo")),
    ("悬疑", Some("xuanyi")),
    ("社会", Some("shehui")),
    ("恋爱", Some("lianai")),
    ("吸血", Some("xixue")),
    ("萝莉", Some("luoli")),
    ("霸总", Some("bazong")),
    ("玄幻", Some("xuanhuan")),
    ("古风", Some("gufeng")),
    ("历史", Some("lishi")),
    ("漫改", Some("mangai")),
    ("游戏", Some("youxi")),
    ("穿越", Some("chuanyue")),
    ("科幻", Some("kehuan")),
    ("都市", Some("dushi")),
    ("武侠", Some("wuxia")),
    ("修真", Some("xiuzhen")),
    ("生活", Some("shenghuo")),
    ("动作", Some("dongzuo")),
    ("精品", Some("jingpin")),
    ("连载", Some("lianzai")),
    ("完结", Some("wanjie")),
];

#[derive(Deserialize)]
struct ResponseDto<T> {
    data: T,
}

#[derive(Deserialize)]
struct ComicListDto {
    data: Vec<ComicDto>,
}

#[derive(Deserialize)]
struct ComicDto {
    #[serde(rename = "comic_id")]
    comic_id: i64,
    #[serde(rename = "comic_name")]
    comic_name: String,
    #[serde(rename = "cover_img")]
    cover_img: Option<String>,
}

#[derive(Deserialize)]
struct ChapterInfoDto {
    #[serde(rename = "current_chapter")]
    current_chapter: ChapterImagesDto,
}

#[derive(Deserialize)]
struct ChapterImagesDto {
    #[serde(rename = "chapter_img_list")]
    chapter_img_list: Vec<String>,
}

impl ComicDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/{}/", self.comic_id),
            title: Some(self.comic_name.clone()),
            thumbnail_url: self
                .cover_img
                .as_ref()
                .map(|cover| cover.replacen("http://", "https://", 1)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

pub struct Kanman {
    info: SourceInfo,
    net: Net,
    listing_last_page: Mutex<Option<i32>>,
    full_list_ends: Mutex<HashMap<String, i32>>,
    full_list_starts: Mutex<HashMap<String, i32>>,
}

impl Kanman {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "看漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("看漫画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            listing_last_page: Mutex::new(None),
            full_list_ends: Mutex::new(HashMap::new()),
            full_list_starts: Mutex::new(HashMap::new()),
        }
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_listing_last_page(&self) -> Result<i32, SourceError> {
        let cached = *self
            .listing_last_page
            .lock()
            .map_err(|_error| SourceError::Other("cache lock poisoned".to_owned()))?;
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let (doc, _base) = self.document(&format!("{BASE_URL}/sort/all.html")).await?;
        let selector = parse_selector("div.J_pages a")?;
        let page = doc
            .select(&selector)
            .filter_map(|anchor| jsoup_text(anchor).parse::<i32>().ok())
            .max()
            .unwrap_or(1);
        if let Ok(mut cache) = self.listing_last_page.lock() {
            *cache = Some(page);
        }
        Ok(page)
    }

    async fn find_full_list_end(&self, sort: &str) -> Result<i32, SourceError> {
        let mut end = self.get_listing_last_page().await?;
        while end > 1 {
            let start = (end - BUNDLE_SIZE + 1).max(1);
            let mut last: Option<i32> = None;
            for page in start..=end {
                let items = self.get_list_page(sort, None, "", page).await?;
                if !items.is_empty() {
                    last = Some(page - start);
                }
            }
            if let Some(offset) = last {
                return Ok(start + offset);
            }
            end = start - 1;
        }
        Ok(1)
    }

    async fn get_full_list(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let cached_end = self
            .full_list_ends
            .lock()
            .ok()
            .and_then(|cache| cache.get(sort).copied());
        let last_page = if let Some(last_page) = cached_end {
            last_page
        } else {
            let last_page = self.find_full_list_end(sort).await?;
            if let Ok(mut cache) = self.full_list_ends.lock() {
                cache.insert(sort.to_owned(), last_page);
            }
            last_page
        };
        let mut start = if page == 1 {
            1
        } else {
            self.full_list_starts
                .lock()
                .ok()
                .and_then(|cache| cache.get(&format!("{sort}:{page}")).copied())
                .unwrap_or((page - 1) * BUNDLE_SIZE + 1)
        };
        let mut comics: Vec<SManga> = Vec::new();
        while comics.is_empty() && start <= last_page {
            let end = (start + BUNDLE_SIZE - 1).min(last_page);
            for current in start..=end {
                comics.extend(self.get_list_page(sort, None, "", current).await?);
            }
            start = end + 1;
        }
        if let Ok(mut cache) = self.full_list_starts.lock() {
            cache.insert(format!("{sort}:{}", page + 1), start);
        }
        let mut seen = HashSet::new();
        comics.retain(|manga| seen.insert(manga.url.clone()));
        Ok(MangasPage {
            mangas: comics,
            has_next_page: start <= last_page,
        })
    }

    async fn get_list_page(
        &self,
        sort: &str,
        category: Option<&str>,
        query: &str,
        page: i32,
    ) -> Result<Vec<SManga>, SourceError> {
        let mut url = format!(
            "{BASE_URL}/api/getsortlist/?orderby={}&search_key={}",
            query_encode(sort),
            query_encode(query)
        );
        if let Some(category) = category {
            url.push_str("&comic_sort=");
            url.push_str(&query_encode(category));
        }
        let _formatted = write!(url, "&page={page}&size={PAGE_SIZE}");
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let dto: ResponseDto<ComicListDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid comic list: {error}")))?;
        Ok(dto.data.data.iter().map(ComicDto::to_smanga).collect())
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let domain = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| {
                base.host_str()
                    .map(|host| host.strip_prefix("www.").unwrap_or(host).to_owned())
            })
            .unwrap_or_default();
        let host = url.host_str().unwrap_or_default();
        if host != domain && !host.ends_with(&format!(".{domain}")) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(comic_id) = segments.first().copied().filter(|segment| {
            !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit())
        }) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/{comic_id}/"),
            ..SManga::default()
        };
        Ok(Some(self.update(&manga).await?.manga))
    }

    async fn update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(&Self::manga_url(manga)).await?;
        let meta = |property: &str| meta_content(&doc, property);
        let update_selector = parse_selector(".update-date")?;
        let intro = doc.select(&parse_selector("div.mhjj")?).next();
        let title = doc
            .select(&parse_selector("div.description h1.title")?)
            .next()
            .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?;
        let genres: Vec<_> = meta("novel:category")
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let details = SManga {
            url: manga.url.clone(),
            title: Some(jsoup_text(title)),
            thumbnail_url: doc
                .select(&parse_selector("meta[property='og:image']")?)
                .next()
                .and_then(|element| attr_abs_url(&base, element, "content")),
            artist: None,
            author: meta("novel:author").filter(|author| !author.trim().is_empty()),
            extra_info: intro
                .and_then(|el| el.select(&update_selector).next())
                .map(jsoup_text)
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: "更新".into(),
                    value,
                })
                .into_iter()
                .collect(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            genres,
            description: description(intro, &base),
            status: match meta("novel:status").as_deref() {
                Some("连载") => ONGOING_STATUS,
                Some("完结") => COMPLETED_STATUS,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        };
        let locked = parse_selector("#j_chapter_list > li.item")?;
        let links = parse_selector("a")?;
        let names = parse_selector("p.name")?;
        let mut chapters = Vec::new();
        for item in doc.select(&locked) {
            let is_locked = item
                .value()
                .has_class("lock", scraper::CaseSensitivity::AsciiCaseInsensitive);
            let link = item
                .select(&links)
                .next()
                .ok_or_else(|| SourceError::Other("Missing chapter link".to_owned()))?;
            let href = Url::parse(&abs_url(&base, link, "href"))
                .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
            let name = item
                .select(&names)
                .next()
                .ok_or_else(|| SourceError::Other("Missing chapter name".to_owned()))?;
            let mut memo = Map::new();
            let prefix = if is_locked {
                memo.insert(LOCKED_MEMO.to_owned(), Value::from(true));
                "🔒 "
            } else {
                ""
            };
            chapters.push(SChapter {
                url: href.path().to_owned(),
                name: format!("{prefix}{}", jsoup_text(name)),
                content_access: if is_locked {
                    ext_common::api::ContentAccess::Locked
                } else {
                    ext_common::api::ContentAccess::Open
                },
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo,
                ..Default::default()
            });
        }
        chapters.reverse();
        if let Some(first) = chapters.first_mut() {
            first.date_upload = meta("novel:update_time").map_or(0, |raw| parse_date(&raw));
        }
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn page_list_for(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.memo.get(LOCKED_MEMO).and_then(Value::as_bool) == Some(true) {
            return Ok(Vec::new());
        }
        let trimmed = chapter.url.trim_matches('/');
        let mut parts = trimmed.split('/');
        let comic_id = parts.next().unwrap_or_default();
        let file = parts.next().unwrap_or_default();
        let url = format!(
            "{BASE_URL}/api/getchapterinfov2?comic_id={}&chapter_newid={}",
            query_encode(comic_id),
            query_encode(file.strip_suffix(".html").unwrap_or(file))
        );
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let dto: ResponseDto<ChapterInfoDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid chapter info: {error}")))?;
        Ok(dto
            .data
            .current_chapter
            .chapter_img_list
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.clone()),
                music_key: None,
            })
            .collect())
    }
}

fn description(intro: Option<ElementRef<'_>>, base: &Url) -> Option<String> {
    let mut sections = Vec::new();
    let intro = intro?;
    if let Ok(content_selector) = Selector::parse(".desc-box .content")
        && let Some(content) = intro.select(&content_selector).next()
    {
        let text = element_to_markdown(content, base);
        if !text.trim().is_empty() {
            sections.push(text);
        }
    }
    if let Ok(update_selector) = Selector::parse(".update-date")
        && let Some(update) = intro.select(&update_selector).next()
    {
        let text = jsoup_text(update);
        if !text.is_empty() {
            sections.push(format!("**更新:** {}", escape_markdown(&text)));
        }
    }
    let joined = sections.join("\n\n");
    (!joined.trim().is_empty()).then_some(joined)
}

fn parse_date(raw: &str) -> i64 {
    let Some(offset) = FixedOffset::east_opt(8 * 3600) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn query_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let character = char::from(byte);
        if byte.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/?".contains(character) {
            out.push(character);
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

fn meta_content(doc: &Html, property: &str) -> Option<String> {
    let selector = Selector::parse(&format!("meta[property='og:{property}']")).ok()?;
    doc.select(&selector)
        .next()
        .and_then(|element| element.attr("content").map(str::to_owned))
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw = element.text().collect::<String>();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(String::from),
        _ => String::new(),
    }
}

fn attr_abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let resolved = abs_url(base, element, attribute);
    (!resolved.is_empty()).then_some(resolved)
}

fn selected_sort(filters: &[FilterChange]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == SORT_FILTER_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    SORTS
        .get(state)
        .map_or_else(|| "click".to_owned(), |(_, value)| (*value).to_owned())
}

fn selected_category(filters: &[FilterChange]) -> Option<String> {
    let state = filters
        .iter()
        .find(|change| change.position == CATEGORY_FILTER_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    CATEGORIES
        .get(state)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

fn http_url(query: &str) -> Option<Url> {
    let trimmed = query.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return None;
    }
    Url::parse(trimmed).ok()
}

#[async_trait]
impl Source for Kanman {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "排序".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Header {
                name: "搜索时忽略分类".to_owned(),
            },
            Filter::Select {
                name: "分类".to_owned(),
                values: CATEGORIES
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
        self.get_full_list(page, "click").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_full_list(page, "date").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let sort = selected_sort(filters);
        let category = if query.trim().is_empty() {
            selected_category(filters)
        } else {
            None
        };
        if query.trim().is_empty() && category.is_none() {
            return self.get_full_list(page, &sort).await;
        }
        let mut comics: Vec<SManga> = Vec::new();
        let mut api_page = 1;
        loop {
            let results = self
                .get_list_page(&sort, category.as_deref(), query, api_page)
                .await?;
            api_page += 1;
            let empty = results.is_empty();
            comics.extend(results);
            if empty {
                break;
            }
        }
        Ok(MangasPage {
            mangas: comics,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.update(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.page_list_for(chapter).await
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
    fn resolves_date_only_metadata_in_shanghai_time() {
        assert_eq!(parse_date("2024-04-19"), 1_713_456_000_000);
        assert_eq!(parse_date(" 2024-01-01 "), 1_704_038_400_000);
        assert_eq!(parse_date("每周五更新"), 0);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn reads_sort_and_category_filters() {
        assert_eq!(selected_sort(&[]), "click");
        let filters = [FilterChange {
            position: SORT_FILTER_POSITION,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(selected_sort(&filters), "shoucang");
        assert_eq!(selected_category(&filters), None);
        let categories = [FilterChange {
            position: CATEGORY_FILTER_POSITION,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(selected_category(&categories).as_deref(), Some("rexue"));
    }

    #[test]
    fn builds_listing_urls_in_okhttp_order() {
        let url = format!(
            "/api/getsortlist/?orderby={}&search_key={}&comic_sort={}&page={}&size={}",
            query_encode("click"),
            query_encode(""),
            query_encode("rexue"),
            2,
            PAGE_SIZE
        );
        assert_eq!(
            url,
            "/api/getsortlist/?orderby=click&search_key=&comic_sort=rexue&page=2&size=48"
        );
        assert_eq!(query_encode("a b"), "a%20b");
    }

    #[test]
    fn builds_manga_and_chapter_urls() {
        let manga = SManga {
            url: "/17745/".to_owned(),
            ..SManga::default()
        };
        assert_eq!(Kanman::manga_url(&manga), "https://www.kanman.com/17745/");
        let chapter = SChapter {
            url: "/17745/di592hua-1711420890.html".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            Kanman::chapter_url(&chapter),
            "https://www.kanman.com/17745/di592hua-1711420890.html"
        );
    }
}
