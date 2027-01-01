use chrono::TimeZone as _;
use chrono_tz::Asia::Shanghai;
use ext_common::api::{Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{
    abs_url, containing, containing_in, first, jsoup_text, parse_selector, strip_domain,
};
use crate::markdown::MarkdownDescription;

pub(crate) fn parse_manga_from_element(
    element: ElementRef<'_>,
    base: &Url,
    title_selector: &str,
) -> Result<Option<SManga>, SourceError> {
    let selector = parse_selector(title_selector)?;
    let Some(link) = element.select(&selector).next() else {
        return Ok(None);
    };
    Ok(Some(SManga {
        title: Some(jsoup_text(link)),
        url: strip_domain(&abs_url(base, link, "href")),
        thumbnail_url: thumbnail_from_style(element)?,
        ..SManga::default()
    }))
}

fn thumbnail_from_style(element: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(".mh-cover")?;
    let Some(style) = element
        .select(&selector)
        .next()
        .and_then(|cover| cover.attr("style"))
    else {
        return Ok(None);
    };
    if !style.contains("url(") {
        return Ok(None);
    }
    let url = style
        .split_once("url(")
        .map_or("", |(_, rest)| rest.split(')').next().unwrap_or(rest));
    Ok(Some(url.trim_matches(['"', '\'']).trim().to_owned()))
}

pub(crate) fn parse_details(document: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let info = first(document, ".banner_detail_form .info")?
        .ok_or_else(|| SourceError::Other("missing manga info".to_owned()))?;
    let title = info_title(info)?;
    let alternate = subtitle(info, "别名")?;
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title.clone()),
        artist: None,
        author: subtitle(info, "作者")?.and_then(|text| joined_authors(&text)),
        alt_titles: alternate.iter().filter(|v| **v != title).cloned().collect(),
        description: MarkdownDescription::default()
            .description(description_text(info)?.as_deref())
            .alt_titles(
                &alternate
                    .into_iter()
                    .filter(|alias| *alias != title)
                    .collect::<Vec<_>>(),
                "别名",
            )
            .build(),
        genre: genres(info)?,
        status: parse_status(status_text(info)?.as_deref()),
        thumbnail_url: cover(document, base)?,
        ..SManga::default()
    })
}

fn info_title(info: ElementRef<'_>) -> Result<String, SourceError> {
    let selector = parse_selector("h1")?;
    Ok(jsoup_text(info.select(&selector).next().ok_or_else(
        || SourceError::Other("missing manga title".to_owned()),
    )?))
}

fn subtitle(info: ElementRef<'_>, needle: &str) -> Result<Option<String>, SourceError> {
    let Some(element) = containing_in(info, ".subtitle", needle)? else {
        return Ok(None);
    };
    let text = jsoup_text(element);
    Ok(Some(
        text.split_once('：')
            .map_or(text.as_str(), |(_, value)| value)
            .trim()
            .to_owned(),
    ))
}

fn joined_authors(text: &str) -> Option<String> {
    let joined = text
        .split('&')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn status_text(info: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let Some(element) = containing_in(info, ".tip span.block", "状态")? else {
        return Ok(None);
    };
    let selector = parse_selector("span")?;
    Ok(element.select(&selector).next().map(jsoup_text))
}

fn genres(info: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let block = parse_selector(".tip span.block")?;
    let anchor = parse_selector("a")?;
    let joined = info
        .select(&block)
        .filter(|element| {
            let text = jsoup_text(*element);
            text.contains("地区") || text.contains("标签")
        })
        .flat_map(|element| element.select(&anchor).map(jsoup_text).collect::<Vec<_>>())
        .collect::<Vec<_>>()
        .join(", ");
    Ok((!joined.is_empty()).then_some(joined))
}

fn description_text(info: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(".content")?;
    Ok(info
        .select(&selector)
        .next()
        .map(jsoup_text)
        .map(|text| text.trim().to_owned()))
}

fn cover(document: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(".banner_detail_form .cover img")?;
    Ok(document
        .select(&selector)
        .next()
        .map(|image| abs_url(base, image, "src")))
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return 0;
    };
    if status.contains("连载") {
        1
    } else if status.contains("完结") {
        2
    } else {
        0
    }
}

pub(crate) fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector("#detail-list-select li a")?;
    let mut chapters: Vec<SChapter> = document
        .select(&selector)
        .map(|element| SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name: jsoup_text(element),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn update_date(document: &Html) -> Result<i64, SourceError> {
    let Some(element) = containing(document, ".tip span.block", "更新时间")? else {
        return Ok(0);
    };
    let text = jsoup_text(element);
    let value = text
        .split_once('：')
        .map_or(text.as_str(), |(_, value)| value)
        .trim();
    Ok(parse_date(value))
}

pub(crate) fn parse_date(value: &str) -> i64 {
    let parts: Vec<&str> = value.split('-').collect();
    let [first, second, third] = parts.as_slice() else {
        return 0;
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        first.parse::<i32>(),
        second.parse::<u32>(),
        third.parse::<u32>(),
    ) else {
        return 0;
    };
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Shanghai.from_local_datetime(&date).single())
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn parse_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let selector = parse_selector(".comicpage img")?;
    Ok(document
        .select(&selector)
        .enumerate()
        .map(|(index, element)| {
            let original = abs_url(base, element, "data-original");
            let url = if original.is_empty() {
                abs_url(base, element, "src")
            } else {
                original
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://www.jjmhw2.top/book/418").expect("url")
    }

    #[test]
    fn list_items_read_the_title_and_cover_style() {
        let html = r#"<div class="mh-item"><a href="/book/1232" title="逆轉食物鏈">
            <p class="mh-cover" style="background-image: url(https://www.jjmhw13.one/static/upload/book/1232/cover.jpg)"></p></a>
            <h2 class="title"><a href="/book/1232">逆轉食物鏈</a></h2></div>"#;
        let document = Html::parse_document(html);
        let selector = parse_selector(".mh-item").expect("selector");
        let element = document.select(&selector).next().expect("item");
        let manga = parse_manga_from_element(element, &base(), ".title a")
            .expect("manga")
            .expect("some");
        assert_eq!(manga.url, "/book/1232");
        assert_eq!(manga.title.as_deref(), Some("逆轉食物鏈"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://www.jjmhw13.one/static/upload/book/1232/cover.jpg")
        );
    }

    #[test]
    fn chapter_dates_are_the_start_of_the_day_in_shanghai() {
        let expected = Shanghai
            .with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
            .single()
            .expect("date")
            .timestamp_millis();
        assert_eq!(parse_date("2026-12-04"), expected);
        assert_eq!(parse_date("2026/12/04"), 0);
    }

    #[test]
    fn statuses_match_the_site_wording() {
        assert_eq!(parse_status(Some("连载中")), 1);
        assert_eq!(parse_status(Some("已完结")), 2);
        assert_eq!(parse_status(Some("其他")), 0);
        assert_eq!(parse_status(None), 0);
    }
}
