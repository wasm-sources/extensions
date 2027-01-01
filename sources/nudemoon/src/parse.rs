use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

pub(crate) const MANGA_SELECTOR: &str = "table.news_pic2";
pub(crate) const NEXT_PAGE_SELECTOR: &str = "a.small";

static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\b\d{1,2}\s+[А-Яа-яЁё]+\s+(?:19|20)\d{2}\b").ok());

const MONTHS: &[(&[&str], u32)] = &[
    (&["января", "январь"], 1),
    (&["февраля", "февраль"], 2),
    (&["марта", "март"], 3),
    (&["апреля", "апрель"], 4),
    (&["мая", "май"], 5),
    (&["июня", "июнь"], 6),
    (&["июля", "июль"], 7),
    (&["августа", "август"], 8),
    (&["сентября", "сентябрь"], 9),
    (&["октября", "октябрь"], 10),
    (&["ноября", "ноябрь"], 11),
    (&["декабря", "декабрь"], 12),
];

fn substring_before(value: &str, pattern: &str) -> String {
    value
        .split_once(pattern)
        .map_or_else(|| value.to_owned(), |(head, _)| head.to_owned())
}

fn substring_after<'a>(value: &'a str, pattern: &str) -> &'a str {
    value.split_once(pattern).map_or(value, |(_, tail)| tail)
}

pub(crate) fn next_page(doc: &Html) -> Result<Option<ElementRef<'_>>, SourceError> {
    let selector = parse_selector(NEXT_PAGE_SELECTOR)?;
    Ok(doc
        .select(&selector)
        .find(|element| jsoup_text(*element).contains('>')))
}

fn link_with_heading(root: ElementRef<'_>) -> Result<Option<ElementRef<'_>>, SourceError> {
    let anchor = parse_selector("a")?;
    let heading = parse_selector("h2")?;
    Ok(root
        .select(&anchor)
        .find(|element| element.select(&heading).next().is_some()))
}

pub(crate) fn parse_mangas(doc: &Html, base: &str) -> Result<MangasPage, SourceError> {
    let row_selector = parse_selector(MANGA_SELECTOR)?;
    let image_selector = parse_selector("a img")?;

    let mut mangas = Vec::new();
    for row in doc.select(&row_selector) {
        let Some(link) = link_with_heading(row)? else {
            continue;
        };
        let title = {
            let text = jsoup_text(link);
            substring_before(&substring_before(&text, " / "), " №")
        };
        let thumbnail_url = row
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|url| !url.is_empty());
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: next_page(doc)?.is_some(),
    })
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &str,
    manga_url: &str,
) -> Result<SManga, SourceError> {
    let heading_selector = parse_selector("h1")?;
    let title = doc
        .select(&heading_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let title = jsoup_text(title);
    let title = substring_before(&substring_before(&title, " / "), " №");

    let row_selector = parse_selector(MANGA_SELECTOR)?;
    let info = doc.select(&row_selector).next();

    let author = match info {
        Some(info) => info
            .select(&parse_selector("a[href*=mangaka]")?)
            .next()
            .map(jsoup_text),
        None => None,
    };
    let genre = info.map(|info| {
        parse_selector("div.tag-links a").map(|selector| {
            info.select(&selector)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", ")
        })
    });
    let genre = match genre {
        Some(result) => Some(result?),
        None => None,
    };

    let description = doc
        .select(&parse_selector(".description")?)
        .next()
        .map(jsoup_text);
    let thumbnail_url = doc
        .select(&parse_selector("meta[property=\"og:image\"]")?)
        .next()
        .map(|meta| abs_url(base, meta, "content"))
        .filter(|url| !url.is_empty());

    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        author,
        genre,
        description,
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn all_chapters_link(doc: &Html, base: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector("td.button a")?;
    Ok(doc
        .select(&selector)
        .find(|link| jsoup_text(*link).contains("Все главы"))
        .map(|link| abs_url(base, link, "href")))
}

pub(crate) fn parse_chapter_rows(doc: &Html, base: &str) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector(MANGA_SELECTOR)?;
    let heading_selector = parse_selector("h2")?;
    let block_selector = parse_selector("tr[valign=top] td[align=left]")?;
    let translator_selector = parse_selector("a[href*=perevod]")?;
    let date_selector = parse_selector("span.small2")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_selector) {
        let Some(link) = link_with_heading(row)? else {
            continue;
        };
        let Some(heading) = link.select(&heading_selector).next() else {
            continue;
        };
        let name = jsoup_text(heading);
        let url = strip_domain(&abs_url(base, link, "href"));
        let block = row.select(&block_selector).next();
        let scanlator = block
            .and_then(|block| block.select(&translator_selector).next())
            .map(jsoup_text);
        let date_upload = block
            .and_then(|block| block.select(&date_selector).next())
            .map_or(0, |date| parse_russian_date(&jsoup_text(date)));
        let chapter_number = substring_after(&name, "№")
            .split(' ')
            .next()
            .unwrap_or("")
            .replace('-', ".")
            .parse::<f32>()
            .unwrap_or(-1.0);
        chapters.push(SChapter {
            url,
            name,
            chapter_number,
            scanlator,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn single_page_chapter(doc: &Html, manga_url: &str) -> Result<SChapter, SourceError> {
    let chapter_name = doc
        .select(&parse_selector("table td.bg_style1 h1")?)
        .next()
        .map_or_else(String::new, |heading| {
            substring_after(&jsoup_text(heading), "/").trim().to_owned()
        });
    let scanlator = doc
        .select(&parse_selector("table.news_pic2 a[href*=perevod]")?)
        .next()
        .map(jsoup_text);
    let cell_selector = parse_selector("td")?;
    let clock_selector = parse_selector("img[src*=time]")?;
    let date_selector = parse_selector("span.small2")?;
    let date_upload = doc
        .select(&cell_selector)
        .find(|cell| cell.select(&clock_selector).next().is_some())
        .and_then(|cell| cell.select(&date_selector).next())
        .map_or(0, |date| parse_russian_date(&jsoup_text(date)));
    Ok(SChapter {
        url: manga_url.to_owned(),
        name: format!("Сингл {chapter_name}"),
        chapter_number: 0.0,
        scanlator,
        date_upload,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_pages(doc: &Html, base: &str) -> Result<Vec<String>, SourceError> {
    let selector = parse_selector("img[loading=lazy]")?;
    Ok(doc
        .select(&selector)
        .filter(|image| image.attr("title").is_some_and(|title| !title.is_empty()))
        .map(|image| abs_url(base, image, "data-src"))
        .collect())
}

pub(crate) fn parse_russian_date(text: &str) -> i64 {
    let Some(regex) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(found) = regex.find(text) else {
        return 0;
    };
    let parts: Vec<&str> = found.as_str().split_whitespace().collect();
    let [day, month, year] = parts[..] else {
        return 0;
    };
    let Ok(day) = day.parse::<u32>() else {
        return 0;
    };
    let Ok(year) = year.parse::<i32>() else {
        return 0;
    };
    let month_lower = month.to_lowercase();
    let Some((_, month)) = MONTHS
        .iter()
        .find(|(names, _)| names.iter().any(|name| *name == month_lower))
    else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, *month, day) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |moment| moment.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_months_parse_to_local_midnight() {
        let date = parse_russian_date("13 Января 2022");
        assert_eq!(date, parse_russian_date("13 января 2022"));
        assert_ne!(date, 0);
        let midnight = Local
            .timestamp_millis_opt(date)
            .earliest()
            .unwrap()
            .date_naive();
        assert_eq!(midnight, NaiveDate::from_ymd_opt(2022, 1, 13).unwrap());
    }

    #[test]
    fn dates_are_extracted_from_surrounding_text() {
        assert_eq!(
            parse_russian_date("some 26 Апреля 2017 noise"),
            parse_russian_date("26 апреля 2017")
        );
        assert_eq!(parse_russian_date("no date here"), 0);
    }

    #[test]
    fn titles_are_trimmed_at_the_separators() {
        let text = "EroNinja / Something № 2";
        assert_eq!(
            substring_before(&substring_before(text, " / "), " №"),
            "EroNinja"
        );
    }
}
