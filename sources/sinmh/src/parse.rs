use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::date::parse_upload;
use crate::filters::Category;
use crate::html::{abs_attr, css, normalize, path_and_query, text};

pub(crate) fn missing() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".into())
}

pub(crate) fn list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = document
        .select(&css("#contList > li, li.list-comic")?)
        .collect::<Vec<_>>();
    let title = css("p > a, h3 > a")?;
    let image = css("img")?;
    let mangas = items
        .into_iter()
        .map(|item| -> Result<SManga, SourceError> {
            let link = item.select(&title).next().ok_or_else(missing)?;
            Ok(SManga {
                url: path_and_query(&abs_attr(base, link, "href")),
                title: Some(text(link)),
                thumbnail_url: thumbnail(base, item, &image),
                ..SManga::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    let next = css("ul.pagination > li.next:not(.disabled)")?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next).next().is_some(),
    })
}

fn thumbnail(base: &Url, item: ElementRef<'_>, image: &Selector) -> Option<String> {
    let img = item.select(image).next()?;
    let src = abs_attr(base, img, "src");
    Some(if src.is_empty() {
        abs_attr(base, img, "data-src")
    } else {
        src
    })
}

pub(crate) fn details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = document
        .select(&css("#comicName")?)
        .next()
        .ok_or_else(missing)?;
    let items = document
        .select(&css(".Introduct_Sub .txtItme")?)
        .collect::<Vec<_>>();
    let icon01 = css(".icon01")?;
    let icon02 = css(".icon02")?;
    let anchor = css("a")?;
    let author = items
        .iter()
        .find(|item| item.select(&icon01).next().is_some())
        .map(|item| text(*item));
    let links = items
        .iter()
        .filter(|item| item.select(&icon02).next().is_some())
        .flat_map(|item| item.select(&anchor))
        .map(|link| {
            let name = text(link);
            name.strip_prefix('#').unwrap_or(&name).to_owned()
        })
        .collect::<Vec<_>>();
    let status = if links.iter().any(|link| link == "连载中") {
        1
    } else if links.iter().any(|link| link == "已完结") {
        2
    } else {
        0
    };
    let mut genres: Vec<String> = Vec::new();
    for link in links
        .iter()
        .filter(|link| !matches!(link.as_str(), "连载中" | "已完结"))
    {
        if !genres.contains(link) {
            genres.push(link.clone());
        }
    }
    let description = match document.select(&css("#full-des")?).next() {
        Some(block) => Some(block),
        None => document.select(&css("#simple-des")?).next(),
    }
    .map(|block| {
        let raw = text(block);
        raw.strip_prefix("介绍:").unwrap_or(&raw).to_owned()
    });
    let thumbnail_url = document
        .select(&css("#Cover img")?)
        .next()
        .map(|img| abs_attr(base, img, "src"));
    Ok(SManga {
        title: Some(text(title)),
        author,
        genre: Some(genres.join(", ")),
        description,
        thumbnail_url,
        status,
        initialized: true,
        ..SManga::default()
    })
}

pub(crate) fn chapters(
    document: &Html,
    base: &Url,
    reverse_items: bool,
) -> Result<Vec<SChapter>, SourceError> {
    let sections = document.select(&css(".chapter-body")?).collect::<Vec<_>>();
    let items = css("li > a")?;
    let mut chapters = Vec::new();
    for section in sections.into_iter().rev() {
        let mut group = section
            .select(&items)
            .map(|anchor| chapter(base, anchor))
            .collect::<Vec<_>>();
        if reverse_items {
            group.reverse();
        }
        chapters.extend(group);
    }
    if let Some(first) = chapters.first_mut() {
        let date = document
            .select(&css(".date")?)
            .next()
            .map_or_else(String::new, last_text_node);
        first.date_upload = parse_upload(&date);
    }
    Ok(chapters)
}

fn chapter(base: &Url, anchor: ElementRef<'_>) -> SChapter {
    let name = anchor
        .children()
        .find_map(ElementRef::wrap)
        .map_or_else(|| text(anchor), text);
    SChapter {
        url: path_and_query(&abs_attr(base, anchor, "href")),
        name,
        ..SChapter::default()
    }
}

fn last_text_node(element: ElementRef<'_>) -> String {
    let raw = element
        .children()
        .filter_map(|node| node.value().as_text().map(|value| value.to_string()))
        .last()
        .unwrap_or_default();
    normalize(&raw)
}

pub(crate) fn categories(document: &Html) -> Result<Vec<Category>, SourceError> {
    let Some(nav) = document.select(&css(".filter-nav")?).next() else {
        return Ok(Vec::new());
    };
    let label = css("label")?;
    let anchor = css("a")?;
    let mut categories = Vec::new();
    for group in nav.children().filter_map(ElementRef::wrap) {
        let Some(name) = group.select(&label).next().map(text) else {
            continue;
        };
        let tags = group.select(&anchor).collect::<Vec<_>>();
        categories.push(Category {
            name,
            values: tags.iter().map(|tag| text(*tag)).collect(),
            uri_parts: tags
                .iter()
                .map(|tag| uri_part(tag.value().attr("href").unwrap_or_default()))
                .collect(),
        });
    }
    Ok(categories)
}

fn uri_part(href: &str) -> String {
    let rest = href.strip_prefix("/list/").unwrap_or(href);
    rest.strip_suffix('/').unwrap_or(rest).to_owned()
}
