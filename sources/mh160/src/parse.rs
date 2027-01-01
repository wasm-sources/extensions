use std::sync::LazyLock;

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, find, raw_attr, selector, text, without_domain};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static VOLUME_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\d+)卷").ok());
static NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)[话話回]").ok());

fn cover_url(base: &Url, img: ElementRef<'_>) -> String {
    let raw = abs_url(base, img, "src");
    raw.split_once("@!")
        .map_or(raw.as_str(), |(head, _)| head)
        .to_owned()
}

fn manga(url: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title: Some(title),
        thumbnail_url,
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn list_items(
    root: ElementRef<'_>,
    css: &str,
    parse: impl Fn(ElementRef<'_>) -> Result<Option<SManga>, SourceError>,
) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    for item in root.select(&selector(css)?) {
        if let Some(manga) = parse(item)? {
            mangas.push(manga);
        }
    }
    Ok(mangas)
}

pub(crate) fn mobile_list(html: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    list_items(html.root_element(), ".itemBox", |item| {
        let Some(link) = find(item, "a.title")? else {
            return Ok(None);
        };
        let thumbnail = find(item, "img")?.map(|img| cover_url(base, img));
        Ok(Some(manga(
            without_domain(&abs_url(base, link, "href")),
            text(link),
            thumbnail,
        )))
    })
}

pub(crate) fn search_list(html: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    list_items(html.root_element(), "ul.mh-search-list > li", |item| {
        let Some(link) = find(item, ".mh-works-title h4 a")? else {
            return Ok(None);
        };
        let thumbnail = find(item, ".mh-nlook-w img")?.map(|img| cover_url(base, img));
        Ok(Some(manga(
            without_domain(&abs_url(base, link, "href")),
            text(link),
            thumbnail,
        )))
    })
}

pub(crate) fn category_list(html: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    list_items(html.root_element(), "#listbody li", |item| {
        let Some(link) = find(item, "a.ImgA")? else {
            return Ok(None);
        };
        let url = without_domain(&abs_url(base, link, "href"));
        let title = match find(item, "a.txtA")? {
            Some(title) => text(title),
            None => fallback_title(raw_attr(link, "href")),
        };
        let thumbnail = find(item, "img")?.map(|img| cover_url(base, img));
        Ok(Some(manga(url, title, thumbnail)))
    })
}

fn fallback_title(href: &str) -> String {
    let trimmed = href.trim_matches('/');
    trimmed
        .rsplit_once('/')
        .map_or(trimmed, |(_, last)| last)
        .to_owned()
}

fn meta_property(html: &Html, name: &str) -> Result<Option<String>, SourceError> {
    let sel = format!("meta[property='{name}']");
    Ok(find(html.root_element(), &sel)?
        .and_then(|el| el.attr("content"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned))
}

pub(crate) fn details(html: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = html.root_element();
    let title = match find(root, ".mh-date-info-name h4 a, .txtItme.h1")? {
        Some(el) => text(el),
        None => page_title(html)?
            .split("漫画,")
            .next()
            .unwrap_or_default()
            .to_owned(),
    };
    let thumbnail = find(root, ".mh-date-bgpic img, #Cover img")?.map(|img| cover_url(base, img));
    let author = meta_property(html, "og:novel:author")?;
    let mut desc = MarkdownDescription::default();
    if let Some(node) = find(root, "#workint, .detailContent p")? {
        desc.description_html(&node.inner_html(), base.as_str(), false);
    }
    let category = meta_property(html, "og:novel:category")?;
    let mut details = manga(String::new(), title, thumbnail);
    details.author.clone_from(&author);
    details.artist = author;
    details.description = desc.build();
    details.genre = category;
    details.status = status(html)?;
    Ok(details)
}

fn page_title(html: &Html) -> Result<String, SourceError> {
    Ok(find(html.root_element(), "title")?.map_or_else(String::new, text))
}

fn status(html: &Html) -> Result<i32, SourceError> {
    for span in html.select(&selector(".works-info-tc span")?) {
        if !text(span).contains("状态") {
            continue;
        }
        if let Some(value) = find(span, "em")? {
            return Ok(match text(value).as_str() {
                "连载中" => STATUS_ONGOING,
                "已完结" | "完结" => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            });
        }
    }
    Ok(STATUS_UNKNOWN)
}

pub(crate) fn chapters(html: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let chapter_links = selector("ul[id^=mh-chapter-list-ol] li a, ul[id^=chapterList_ul] li a")?;
    let mut chapters = Vec::new();
    for link in html.select(&chapter_links) {
        let name = text(link);
        let volume = VOLUME_RE
            .as_ref()
            .and_then(|re| re.captures(&name))
            .and_then(|cap| cap.get(1))
            .and_then(|m| m.as_str().parse::<i32>().ok())
            .map(|v| v.to_string());
        let parsed_number = NUMBER_RE
            .as_ref()
            .and_then(|re| re.captures(&name))
            .and_then(|cap| cap.get(1))
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .filter(|n| n.is_finite());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is legacy f32 alongside string number"
        )]
        let chapter_number = parsed_number.map_or(-1.0, |n| n as f32);
        let number = if let Some(n) = parsed_number {
            Some(chapter_number_string(n))
        } else if volume.is_some() || name.contains("番外") {
            None
        } else {
            Some("nan".to_owned())
        };
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href")),
            name,
            chapter_number,
            volume,
            number,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}
