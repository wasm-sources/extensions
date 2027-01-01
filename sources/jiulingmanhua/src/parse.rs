use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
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

pub(crate) fn details(document: &Html, base: &Url) -> Result<(SManga, Vec<SChapter>), SourceError> {
    let title = document
        .select(&css(".view-sub h1.title")?)
        .next()
        .map(text)
        .ok_or_else(missing)?;
    let thumbnail_url = document
        .select(&css("#Cover mip-img")?)
        .next()
        .map(|img| abs_attr(base, img, "src"));
    let author = info(document, "作者")?.map(text);
    let mut genres: Vec<String> = Vec::new();
    genres.extend(info(document, "类别")?.map(text));
    genres.extend(info(document, "地区")?.map(text));
    if let Some(theme) = info(document, "主题")? {
        for tag in theme.select(&css("a")?) {
            let name = text(tag);
            genres.push(name.strip_prefix('#').unwrap_or(&name).to_owned());
        }
    }
    genres.retain(|genre| !genre.is_empty());
    let status = match info(document, "状态")?.map(text).as_deref() {
        Some("连载中") => 1,
        Some("已完结") => 2,
        _ => 0,
    };
    let alt_titles = info(document, "别名")?
        .map_or_else(String::new, text)
        .split(',')
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty() && *name != title)
        .fold(Vec::new(), |mut titles: Vec<String>, name| {
            if !titles.contains(&name) {
                titles.push(name);
            }
            titles
        });
    let summary = document
        .select(&css("p.txtDesc")?)
        .next()
        .map(text)
        .map(|summary| {
            summary
                .strip_prefix("简介：")
                .unwrap_or(&summary)
                .to_owned()
        });
    let manga = SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        description: markdown_description(summary, &alt_titles),
        alt_titles,
        original_language: match info(document, "地区")?.map(text).as_deref() {
            Some("日本" | "日漫") => Some("ja"),
            Some("韩国" | "韩漫") => Some("ko"),
            Some("国漫" | "国产" | "大陆" | "内地" | "中国" | "港台") => Some("zh"),
            _ => None,
        }
        .map(str::to_owned),
        initialized: true,
        ..SManga::default()
    };
    Ok((manga, chapters(document, base)?))
}

fn markdown_description(summary: Option<String>, alt_titles: &[String]) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(summary) = summary.filter(|summary| !summary.is_empty()) {
        sections.push(summary);
    }
    if !alt_titles.is_empty() {
        let bullets = alt_titles
            .iter()
            .map(|title| format!("- {title}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("**别名:**\n{bullets}"));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn info<'a>(document: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let dd = css("dd")?;
    let dt = css("dt")?;
    for row in document.select(&css("dl.pic_zi")?) {
        if row.select(&dt).any(|term| text(term).contains(label))
            && let Some(value) = row.select(&dd).next()
        {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let sections = document.select(&css("ul.Drama")?).collect::<Vec<_>>();
    let items = css("li > a")?;
    let mut chapters = Vec::new();
    for section in sections.into_iter().rev() {
        let mut group = section
            .select(&items)
            .map(|anchor| chapter(base, anchor))
            .collect::<Vec<_>>();
        group.reverse();
        chapters.extend(group);
    }
    if let Some(first) = chapters.first_mut() {
        let date = date_text(document)?;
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

fn date_text(document: &Html) -> Result<String, SourceError> {
    let dd = css("dd")?;
    for row in document.select(&css("dl.pic_zi")?) {
        if !text(row).contains("更新于") {
            continue;
        }
        if let Some(value) = row.select(&dd).next() {
            return Ok(last_text_node(value));
        }
    }
    Ok(String::new())
}

fn last_text_node(element: ElementRef<'_>) -> String {
    let raw = element
        .children()
        .filter_map(|node| node.value().as_text().map(|value| value.to_string()))
        .last()
        .unwrap_or_default();
    normalize(&raw)
}

pub(crate) fn pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let count: usize = document
        .select(&css("#k_total")?)
        .next()
        .map(text)
        .ok_or_else(missing)?
        .parse()
        .map_err(|_error| missing())?;
    let chapter_url = base.clone();
    let id = chapter_url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or_default()
        .trim_end_matches(".html")
        .to_owned();
    (1..=count)
        .map(|number| {
            if number == 1 {
                return Ok(Page {
                    index: 0,
                    url: chapter_url.to_string(),
                    image_url: Some(page_image(document, base)?),
                    music_key: None,
                });
            }
            let mut page_url = chapter_url.clone();
            page_url
                .path_segments_mut()
                .map_err(|()| missing())?
                .pop()
                .push(&format!("{id}-{number}.html"));
            Ok(Page {
                index: i32::try_from(number - 1).unwrap_or(i32::MAX),
                url: page_url.to_string(),
                image_url: None,
                music_key: None,
            })
        })
        .collect()
}

pub(crate) fn page_image(document: &Html, base: &Url) -> Result<String, SourceError> {
    document
        .select(&css("#chapter-image img")?)
        .next()
        .map(|img| abs_attr(base, img, "src"))
        .ok_or_else(missing)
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
