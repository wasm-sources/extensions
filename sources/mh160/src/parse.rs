use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, find, raw_attr, selector, text, without_domain};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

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
        let Some(link) = find(item, ".itemTxt a.title")? else {
            return Ok(None);
        };
        let thumbnail = find(item, ".itemImg img")?.map(|img| abs_url(base, img, "src"));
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
        let thumbnail = find(item, ".mh-nlook-w img")?.map(|img| abs_url(base, img, "src"));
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
        let thumbnail = find(link, "img")?.map(|img| abs_url(base, img, "src"));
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

pub(crate) fn details(html: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = html.root_element();
    let title = match find(root, ".mh-date-info-name h4 a")? {
        Some(link) => text(link),
        None => match find(root, ".txtItme.h1")? {
            Some(heading) => text(heading),
            None => page_title(html)?
                .split("漫画,")
                .next()
                .unwrap_or_default()
                .to_owned(),
        },
    };
    let thumbnail = match find(root, ".mh-date-bgpic img")? {
        Some(img) => Some(abs_url(base, img, "src")),
        None => find(root, "#Cover img")?.map(|img| abs_url(base, img, "src")),
    };
    let author = author(html)?;
    let description = match find(root, "#workint")? {
        Some(node) => Some(text(node)),
        None => find(root, ".detailContent p")?.map(text),
    };
    let mut details = manga(String::new(), title, thumbnail);
    details.author.clone_from(&author);
    details.artist = author;
    details.description = description;
    details.status = status(html)?;
    Ok(details)
}

fn page_title(html: &Html) -> Result<String, SourceError> {
    Ok(find(html.root_element(), "title")?.map_or_else(String::new, text))
}

fn author(html: &Html) -> Result<Option<String>, SourceError> {
    if let Some(name) = find(html.root_element(), ".works-info-tc .one em")? {
        return Ok(Some(text(name)));
    }
    for item in html.select(&selector(".sub_r .txtItme")?) {
        let value = text(item);
        if value.contains("作者") {
            let after = value
                .split_once("作者：")
                .map_or(value.as_str(), |(_, rest)| rest);
            return Ok(Some(after.trim().to_owned()));
        }
    }
    Ok(None)
}

fn status(html: &Html) -> Result<i32, SourceError> {
    for span in html.select(&selector("p.works-info-tc span")?) {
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
        let name = match find(link, "p")? {
            Some(paragraph) => text(paragraph),
            None => text(link),
        };
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}
