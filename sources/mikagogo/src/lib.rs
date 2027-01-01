mod html;
mod markdown;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone};
use chrono_tz::Asia::Shanghai;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, jsoup_text};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mikagogo.com";
const SOURCE_ID: i64 = 32_954_900_499_175_308;
const STATUS_COMPLETED: i32 = 2;
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const NOT_DESCRIPTION: &str =
    ".horizontal-image-gallery, .page_imges, h2.kj, .guest_down, .kz-dtpost-div";

const CATEGORIES: &[(&str, &str)] = &[
    ("全部", "0"),
    ("插画精选", "7"),
    ("P站画师", "3"),
    ("P站美图", "2"),
    ("图集画册", "8"),
    ("动漫壁纸", "5"),
    ("电脑壁纸", "6"),
    ("插画", "4"),
    ("COSPLAY", "12"),
    ("动漫快讯", "9"),
    ("动漫下载", "617"),
    ("周边", "387"),
    ("未分类", "1"),
];

const SORTS: &[(&str, &str)] = &[
    ("发布时间", "date"),
    ("评论最多", "comment_count"),
    ("浏览数量", "views"),
    ("点赞最多", "zan"),
];

static DATE_PREFIX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\d{4}-").ok());

pub struct Mikagogo {
    info: SourceInfo,
    net: Net,
}

impl Mikagogo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "米卡插画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("米卡插画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn send_doc(&self, request: Request) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(request).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push(&manga.url);
        Ok(url.into())
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push(&chapter.url);
        Ok(url.into())
    }

    fn post_list_request(page: i32, category: &str, order_by: &str) -> Request {
        let body = format!(
            "action=postlist_newajax&type=sxpost&cat={}&term=category&paged={page}&orderby={order_by}",
            encode_body_component(category),
        );
        Request::post(
            format!("{BASE_URL}/wp-admin/admin-ajax.php"),
            body.into_bytes(),
        )
        .header(
            "Content-Type",
            "application/x-www-form-urlencoded; charset=UTF-8",
        )
        .header("X-Requested-With", "XMLHttpRequest")
    }

    async fn get_post_list(
        &self,
        page: i32,
        category: &str,
        order_by: &str,
    ) -> Result<MangasPage, SourceError> {
        let request = Self::post_list_request(page, category, order_by);
        let response = self.net.send(request).await?.success()?;
        let result: PostListResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse post list: {error}")))?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let mangas = match result.data.html {
            Some(html) => post_mangas(&Html::parse_fragment(&html), &base)?,
            None => Vec::new(),
        };
        Ok(MangasPage {
            mangas,
            has_next_page: result.data.status == 1,
        })
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn encode_body_component(input: &str) -> String {
    use std::fmt::Write as _;
    input.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push('+');
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
        out
    })
}

fn encode_query_component(input: &str) -> String {
    use std::fmt::Write as _;
    input.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
        out
    })
}

fn path_segment(url: &str, index: usize) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    parsed
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .nth(index)
        .map(str::to_owned)
}

fn post_mangas(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let items = selector(".kzpost-data")?;
    let titles = selector(".posr-tit")?;
    let links = selector("a")?;
    let images = selector("img.cardImage")?;
    let mut mangas = Vec::new();
    for item in doc.select(&items) {
        let title = item
            .select(&titles)
            .next()
            .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
        let title = jsoup_text(title);
        if title.is_empty() {
            continue;
        }
        let href = item
            .select(&links)
            .next()
            .map(|link| abs_url(base, link, "href"))
            .ok_or_else(|| SourceError::Other("missing post link".to_owned()))?;
        let Some(id) = path_segment(&href, 0) else {
            continue;
        };
        mangas.push(SManga {
            url: id,
            title: Some(title),
            thumbnail_url: item
                .select(&images)
                .next()
                .map(|image| abs_url(base, image, "data-original")),
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDateTime::parse_from_str(text.trim(), DATE_FORMAT) else {
        return 0;
    };
    Shanghai
        .from_local_datetime(&date)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn meta_date(doc: &Html) -> Option<String> {
    let metas = selector(".kz-post-meta").ok()?;
    let meta = doc.select(&metas).next()?;
    meta.children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "span")
        .map(jsoup_text)
        .find(|text| {
            DATE_PREFIX
                .as_ref()
                .is_some_and(|regex| regex.is_match(text))
        })
}

fn detach_matching(fragment: &mut Html, css: &str) -> Result<(), SourceError> {
    let selector = selector(css)?;
    let ids: Vec<_> = fragment
        .select(&selector)
        .map(|element| element.id())
        .collect();
    for id in ids {
        if let Some(mut node) = fragment.tree.get_mut(id) {
            node.detach();
        }
    }
    Ok(())
}

fn detach_sibling_paragraphs(fragment: &mut Html) -> Result<(), SourceError> {
    let paragraphs = selector("p")?;
    let images = selector("img")?;
    let ids: Vec<_> = fragment
        .select(&paragraphs)
        .filter(|paragraph| paragraph.select(&images).next().is_none())
        .filter(|paragraph| {
            paragraph
                .prev_siblings()
                .filter_map(ElementRef::wrap)
                .any(|sibling| {
                    sibling.value().name() == "h2"
                        && sibling
                            .attr("class")
                            .is_some_and(|class| class.split_whitespace().any(|name| name == "kj"))
                })
        })
        .map(|paragraph| paragraph.id())
        .collect();
    for id in ids {
        if let Some(mut node) = fragment.tree.get_mut(id) {
            node.detach();
        }
    }
    Ok(())
}

fn description(content: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let mut fragment = Html::parse_fragment(&content.inner_html());
    detach_matching(&mut fragment, NOT_DESCRIPTION)?;
    detach_sibling_paragraphs(&mut fragment)?;
    let markdown = element_to_markdown(fragment.root_element(), base);
    let markdown = markdown.trim().to_owned();
    Ok((!markdown.is_empty()).then_some(markdown))
}

fn parse_details(doc: &Html, manga: &SManga, base: &Url) -> Result<SManga, SourceError> {
    let content = doc
        .select(&selector("#content .content_left")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing post content".to_owned()))?;
    let title = doc
        .select(&selector(".kz-single-data h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
    let mut tags: Vec<String> = Vec::new();
    for tag in doc.select(&selector(".kz-post_tags_list a")?) {
        let tag = jsoup_text(tag);
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url: content
            .select(&selector("img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        genre: (!tags.is_empty()).then(|| tags.join(", ")),
        description: description(content, base)?,
        status: STATUS_COMPLETED,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn chapter_from(doc: &Html, manga: &SManga) -> SChapter {
    SChapter {
        url: manga.url.clone(),
        name: "Gallery".to_owned(),
        date_upload: parse_date(meta_date(doc).as_deref()),
        ..SChapter::default()
    }
}

fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = selector("#content .content_left img")?;
    Ok(doc
        .select(&images)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, image, "src")),
            music_key: None,
        })
        .collect())
}

#[derive(Deserialize)]
struct PostListResponse {
    data: PostList,
}

#[derive(Deserialize)]
struct PostList {
    html: Option<String>,
    #[serde(rename = "starus", default)]
    status: i32,
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "关键词搜索时排序无效".to_owned(),
        },
        Filter::Select {
            name: "分类".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "排序".to_owned(),
            values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        },
    ]
}

fn select_index(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for Mikagogo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        self.get_post_list(page, "0", "views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_post_list(page, "0", "date").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = CATEGORIES
            .get(select_index(filters, 1))
            .map_or("0", |(_, value)| *value);
        let order_by = SORTS
            .get(select_index(filters, 2))
            .map_or("date", |(_, value)| *value);
        if query.is_empty() {
            return self.get_post_list(page, category, order_by).await;
        }
        let mut url = format!("{BASE_URL}/");
        if page > 1 {
            let _formatted = write!(url, "page/{page}");
        }
        let _formatted = write!(url, "?s={}", encode_query_component(query.trim()));
        if category != "0" {
            let _formatted = write!(url, "&cat={category}");
        }
        let (doc, base) = self.send_doc(Request::get(url)).await?;
        let mangas = post_mangas(&doc, &base)?;
        let next = selector("a.next.page-numbers")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .send_doc(Request::get(Self::manga_url(&manga)?))
            .await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &manga, &base)?,
            chapters: vec![chapter_from(&doc, &manga)],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url(chapter)?;
        let numbers = selector(".page_imges a.page-numbers")?;
        let (mut pages, last_page) = {
            let (doc, base) = self.send_doc(Request::get(url)).await?;
            let last_page = doc
                .select(&numbers)
                .filter_map(|number| jsoup_text(number).parse::<i32>().ok())
                .max()
                .unwrap_or(1);
            (parse_pages(&doc, &base)?, last_page)
        };
        for page in 2..=last_page {
            let (doc, base) = self
                .send_doc(Request::get(format!(
                    "{}/{page}",
                    Self::chapter_url(chapter)?
                )))
                .await?;
            pages.extend(parse_pages(&doc, &base)?);
        }
        for (index, page) in pages.iter_mut().enumerate() {
            page.index = i32::try_from(index).unwrap_or(i32::MAX);
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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
    fn dates_are_shanghai_wall_clock() {
        assert_eq!(parse_date(Some("2025-1-8 09:40:31")), 1_736_300_431_000);
        assert_eq!(parse_date(Some("2024-12-31 00:00:00")), 1_735_574_400_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("nope")), 0);
    }

    #[test]
    fn form_bodies_use_the_original_field_order() {
        let request = Mikagogo::post_list_request(2, "12", "views");
        assert_eq!(
            request.body,
            Some(
                b"action=postlist_newajax&type=sxpost&cat=12&term=category&paged=2&orderby=views"
                    .to_vec()
            )
        );
    }

    #[test]
    fn category_options_match_the_site() {
        assert_eq!(CATEGORIES.len(), 13);
        assert_eq!(*CATEGORIES.first().unwrap(), ("全部", "0"));
        assert_eq!(*CATEGORIES.get(9).unwrap(), ("动漫快讯", "9"));
        assert_eq!(*SORTS.get(2).unwrap(), ("浏览数量", "views"));
    }

    #[test]
    fn filter_states_default_to_the_first_option() {
        assert_eq!(select_index(&[], 1), 0);
        let change = FilterChange {
            position: 2,
            select_state: Some(3),
            ..FilterChange::default()
        };
        assert_eq!(select_index(&[change], 2), 3);
    }

    #[test]
    fn manga_ids_come_from_the_first_path_segment() {
        assert_eq!(
            path_segment("https://mikagogo.com/6761", 0).as_deref(),
            Some("6761")
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
