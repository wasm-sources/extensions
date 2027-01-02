use chrono::DateTime;
use ext_common::api::{Page, SChapter, SourceError};
use scraper::Html;
use url::Url;

use crate::html::{abs_url, own_text, parse_selector, strip_domain};

pub(crate) fn search_slugs(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let link_sel = parse_selector(r#"div > a[href*="/manga/"]"#)?;
    let img_sel = parse_selector("img")?;
    let mut slugs = Vec::new();
    for link in doc.select(&link_sel) {
        if link.select(&img_sel).next().is_none() {
            continue;
        }
        let url = Url::parse(&abs_url(base, link, "href"));
        if let Some(slug) = url.ok().and_then(|url| {
            url.path_segments()
                .and_then(|mut parts| parts.nth(1).map(str::to_owned))
        }) && !slugs.contains(&slug)
        {
            slugs.push(slug);
        }
    }
    Ok(slugs)
}

pub(crate) fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let button_sel = parse_selector("button")?;
    let svg_sel = parse_selector("svg")?;
    Ok(doc
        .select(&button_sel)
        .any(|button| button.select(&svg_sel).next().is_some()))
}

pub(crate) fn chapter_items(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector("div a")?;
    let time_sel = parse_selector("time")?;
    let name_sel = parse_selector("span")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let Some(time) = link.select(&time_sel).next() else {
            continue;
        };
        let name = link
            .select(&name_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: own_text(name),
            date_upload: parse_date(time.attr("datetime").unwrap_or_default()),
            number: Some("nan".to_owned()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_date(text: &str) -> i64 {
    DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("section[data-image-data] img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}
