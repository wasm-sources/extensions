use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use url::Url;

use crate::date::parse_relative_date;
use crate::html::{
    abs_url, img_attr, jsoup_text, own_text, parse_selector, select_with_contains, strip_domain,
};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const ONGOING_STATUS: &[&str] = &["ongoing", "đang ra"];
const COMPLETED_STATUS: &[&str] = &["completed", "hoàn thành", "truyện full"];

pub(crate) fn parse_popular(
    doc: &Html,
    base: &Url,
    selector: &str,
) -> Result<MangasPage, SourceError> {
    let link_sel = parse_selector(".info-item a")?;
    let img_sel = parse_selector(".img-item img")?;
    let mut mangas = Vec::new();
    for el in select_with_contains(doc, selector)? {
        let link = el
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing popular manga link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(link.attr("href").unwrap_or("")),
            title: Some(jsoup_text(link)),
            thumbnail_url: el.select(&img_sel).next().map(|img| img_attr(base, img)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
    selector: &str,
    next_page_selector: Option<&str>,
) -> Result<MangasPage, SourceError> {
    let link_sel = parse_selector(".item-summary a")?;
    let img_sel = parse_selector(".item-thumb img")?;
    let mut mangas = Vec::new();
    for el in select_with_contains(doc, selector)? {
        let link = el
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga list link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(link.attr("href").unwrap_or("")),
            title: Some(jsoup_text(link)),
            thumbnail_url: el.select(&img_sel).next().map(|img| img_attr(base, img)),
            ..SManga::default()
        });
    }
    let has_next_page = match next_page_selector {
        Some(sel) => doc.select(&parse_selector(sel)?).next().is_some(),
        None => false,
    };
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn find_summary_content(doc: &Html, heading: &str) -> Result<Option<String>, SourceError> {
    let heading_sel = parse_selector("div.summary-heading")?;
    let needle = heading.to_lowercase();
    for el in doc.select(&heading_sel) {
        if !jsoup_text(el).to_lowercase().contains(&needle) {
            continue;
        }
        if let Some(sib) = next_element_sibling(el)
            && sib.value().name() == "div"
            && sib
                .value()
                .classes()
                .any(|class| class == "summary-content")
        {
            return Ok(Some(jsoup_text(sib)));
        }
    }
    Ok(None)
}

fn next_element_sibling(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut sibling = el.next_sibling();
    while let Some(node) = sibling {
        if let Some(element) = ElementRef::wrap(node) {
            return Some(element);
        }
        sibling = node.next_sibling();
    }
    None
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    author_heading: &str,
    status_heading: &str,
) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("div.post-title h1")?;
    let desc_sel = parse_selector("div.summary__content")?;
    let genre_sel = parse_selector("div.genres-content a[rel=tag]")?;
    let img_sel = parse_selector("div.summary_image img")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    let status_text = find_summary_content(doc, status_heading)?.unwrap_or_default();
    let status_lower = status_text.to_lowercase();
    let manga_status = if ONGOING_STATUS.iter().any(|s| status_lower.contains(s)) {
        STATUS_ONGOING
    } else if COMPLETED_STATUS.iter().any(|s| status_lower.contains(s)) {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    };

    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();

    Ok(SManga {
        title: Some(title),
        author: find_summary_content(doc, author_heading)?,
        description: doc.select(&desc_sel).next().map(jsoup_text),
        genre: Some(genres.join(", ")),
        status: manga_status,
        thumbnail_url: doc.select(&img_sel).next().map(|img| img_attr(base, img)),
        initialized: true,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    selector: &str,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector(selector)?;
    let link_sel = parse_selector("a")?;
    let date_sel = parse_selector("span.chapter-release-date")?;
    let mut chapters = Vec::new();
    for el in doc.select(&item_sel) {
        let link = el
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let date_upload = el
            .select(&date_sel)
            .next()
            .map_or(0, |span| parse_relative_date(&jsoup_text(span), now_ms));
        chapters.push(SChapter {
            url: strip_domain(link.attr("href").unwrap_or("")),
            name: jsoup_text(link),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_readmore_url(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(".c-chapter-readmore")?;
    let url = doc
        .select(&sel)
        .next()
        .map(|el| abs_url(base, el, "data-ajax-url"))
        .filter(|value| !value.is_empty());
    Ok(url)
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    selector: &str,
) -> Result<Vec<Page>, SourceError> {
    let sel = parse_selector(selector)?;
    let mut pages = Vec::new();
    for (idx, el) in doc.select(&sel).enumerate() {
        pages.push(Page {
            index: i32::try_from(idx).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(img_attr(base, el)),
            music_key: None,
        });
    }
    Ok(pages)
}

pub(crate) fn parse_genres(
    doc: &Html,
    base: &Url,
    selector: &str,
    genre_meta_name: bool,
) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector(selector)?;
    let meta_sel = parse_selector(".genre-meta .name")?;
    let mut genres = Vec::new();
    for el in doc.select(&sel) {
        let name = if genre_meta_name {
            el.select(&meta_sel)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            own_text(el)
        };
        let href = abs_url(base, el, "href");
        let Ok(url) = Url::parse(&href) else {
            continue;
        };
        let id = url.path().trim_start_matches('/').to_owned();
        genres.push((name, id));
    }
    Ok(genres)
}
