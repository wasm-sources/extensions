use chrono::{DateTime, Local, Months, NaiveDate, TimeDelta, TimeZone, Utc};
use ext_common::api::{SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::comic_type_language;
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{abs_url, image_url, jsoup_text, parse_selector, strip_domain};

const ALT_TITLE_SEPARATOR: &str = r" [/|] ";
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

pub(crate) fn parse_archive_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector(".mrm-results__grid .mrm-r-item")?;
    let link_sel = parse_selector("a.mrm-r-item__link")?;
    let title_sel = parse_selector(".mrm-r-item__title")?;
    let thumb_sel = parse_selector(".mrm-r-item__art img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let link = required(card, &link_sel, "missing manga link")?;
        let title = card.select(&title_sel).next().map_or_else(
            || link.attr("title").unwrap_or_default().to_owned(),
            jsoup_text,
        );
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url: card
                .select(&thumb_sel)
                .next()
                .and_then(|img| image_url(img, base)),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn parse_mtl_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector("div.manga-card")?;
    let link_sel = parse_selector(".manga-title a")?;
    let thumb_sel = parse_selector(".manga-thumb img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let link = required(card, &link_sel, "missing manga link")?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: card
                .select(&thumb_sel)
                .next()
                .and_then(|img| image_url(img, base)),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn has_next_page(doc: &Html, selector: &str) -> Result<bool, SourceError> {
    Ok(doc.select(&parse_selector(selector)?).next().is_some())
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.mrm-hero__title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let cover_sel = parse_selector(".mrm-hero__cover img")?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .and_then(|img| image_url(img, base));
    let kind = summary_content(doc, "Type")?;
    let original_language = kind
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);
    let genre = genres(doc, kind)?;
    let alt_titles = parse_alt_titles(doc, &title)?;
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author: joined_links(doc, ".author-content a")?,
        artist: joined_links(doc, ".artist-content a")?,
        description: description(doc, base)?,
        alt_titles,
        genre,
        original_language,
        status: status(doc)?,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector("li.wp-manga-chapter")?;
    let link_sel = parse_selector("a")?;
    let date_sel = parse_selector(".chapter-release-date")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let link = required(item, &link_sel, "missing chapter link")?;
        let date = item.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            date_upload: chapter_date(date.as_deref(), now),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn required<'a>(
    parent: ElementRef<'a>,
    selector: &scraper::Selector,
    message: &str,
) -> Result<ElementRef<'a>, SourceError> {
    parent
        .select(selector)
        .next()
        .ok_or_else(|| SourceError::Other(message.to_owned()))
}

fn joined_links(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(css)?;
    let names: Vec<String> = doc.select(&sel).map(jsoup_text).collect();
    Ok(non_empty(names.join(", ")))
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn genres(doc: &Html, kind: Option<String>) -> Result<Option<String>, SourceError> {
    let mut names: Vec<String> = Vec::new();
    for css in [".mrm-genres__list a", ".tags-content a"] {
        let sel = parse_selector(css)?;
        names.extend(doc.select(&sel).map(jsoup_text));
    }
    if let Some(kind) = kind {
        names.push(kind);
    }
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| seen.insert(name.to_lowercase()));
    Ok(non_empty(names.join(", ")))
}

fn parse_alt_titles(doc: &Html, title: &str) -> Result<Vec<String>, SourceError> {
    let alt_sel = parse_selector("#mrm-hero-alt-text")?;
    let alt_text = doc
        .select(&alt_sel)
        .next()
        .map_or_else(String::new, jsoup_text);
    if alt_text.is_empty() {
        return Ok(Vec::new());
    }
    let separator =
        Regex::new(ALT_TITLE_SEPARATOR).map_err(|error| SourceError::Other(error.to_string()))?;
    let title_trimmed = title.trim();
    let mut out = Vec::new();
    for part in separator.split(&alt_text) {
        let trimmed = part.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case(title_trimmed)
            && !out.iter().any(|existing: &String| existing == trimmed)
        {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

fn description(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let summary_sel = parse_selector(".summary__content")?;
    let mut markdown = MarkdownDescription::default();
    if let Some(summary) = doc.select(&summary_sel).next() {
        markdown.description_html(&summary.html(), base.as_str(), false);
    }
    Ok(markdown.build())
}

fn status(doc: &Html) -> Result<i32, SourceError> {
    let status = summary_content(doc, "Status")?.map(|text| text.to_lowercase());
    Ok(match status.as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("canceled") => 5,
        Some("on hold") => 6,
        _ => 0,
    })
}

fn summary_content(doc: &Html, heading: &str) -> Result<Option<String>, SourceError> {
    let item_sel = parse_selector(".post-content_item")?;
    let heading_sel = parse_selector(".summary-heading")?;
    let content_sel = parse_selector(".summary-content")?;
    for item in doc.select(&item_sel) {
        let matches = item
            .select(&heading_sel)
            .next()
            .is_some_and(|el| jsoup_text(el) == heading);
        if matches {
            return Ok(item.select(&content_sel).next().map(jsoup_text));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy)]
enum Unit {
    Seconds,
    Minutes,
    Hours,
    Days,
    Weeks,
    Months,
    Years,
}

fn chapter_date(text: Option<&str>, now: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let lower = text.to_lowercase();
    let parsed = if lower.ends_with(" ago") {
        relative_date(&lower, now)
    } else {
        absolute_date(text)
    };
    parsed.unwrap_or(0)
}

fn relative_date(value: &str, now: i64) -> Option<i64> {
    let amount: i64 = value.split(' ').next()?.parse().ok()?;
    let unit = if value.contains("min") {
        Unit::Minutes
    } else if value.contains("hour") {
        Unit::Hours
    } else if value.contains("day") {
        Unit::Days
    } else if value.contains("week") {
        Unit::Weeks
    } else if value.contains("month") {
        Unit::Months
    } else if value.contains("year") {
        Unit::Years
    } else {
        Unit::Seconds
    };
    let time = DateTime::<Utc>::from_timestamp_millis(now)?;
    let shifted = match unit {
        Unit::Months => time.checked_sub_months(Months::new(u32::try_from(amount).ok()?))?,
        Unit::Years => {
            let months = u32::try_from(amount.checked_mul(12)?).ok()?;
            time.checked_sub_months(Months::new(months))?
        }
        fixed @ (Unit::Seconds | Unit::Minutes | Unit::Hours | Unit::Days | Unit::Weeks) => {
            let seconds = amount.checked_mul(seconds_per(fixed))?;
            time.checked_sub_signed(TimeDelta::try_seconds(seconds)?)?
        }
    };
    Some(shifted.timestamp_millis())
}

const fn seconds_per(unit: Unit) -> i64 {
    match unit {
        Unit::Seconds | Unit::Months | Unit::Years => 1,
        Unit::Minutes => 60,
        Unit::Hours => 3_600,
        Unit::Days => 86_400,
        Unit::Weeks => 604_800,
    }
}

fn absolute_date(text: &str) -> Option<i64> {
    let mut parts = text.split([' ', ',']).filter(|part| !part.is_empty());
    let month = month_number(parts.next()?)?;
    let day: u32 = parts.next()?.parse().ok()?;
    let year: i32 = parts.next()?.parse().ok()?;
    let midnight = NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(0, 0, 0)?;
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map(|local| local.timestamp_millis())
}

fn month_number(name: &str) -> Option<u32> {
    let lower = name.to_lowercase();
    MONTHS
        .iter()
        .position(|month| *month == lower)
        .and_then(|index| u32::try_from(index + 1).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_000_000_000;

    #[test]
    fn relative_dates_subtract_from_the_clock() {
        assert_eq!(chapter_date(Some("5 minutes ago"), NOW), NOW - 300_000);
        assert_eq!(chapter_date(Some("2 hours ago"), NOW), NOW - 7_200_000);
        assert_eq!(chapter_date(Some("3 days ago"), NOW), NOW - 259_200_000);
        assert_eq!(chapter_date(Some("1 week ago"), NOW), NOW - 604_800_000);
        assert_eq!(chapter_date(Some("1 hour"), NOW), 0);
        assert_eq!(chapter_date(None, NOW), 0);
    }

    #[test]
    fn absolute_dates_use_the_english_long_format() {
        let expected = Local
            .from_local_datetime(
                &NaiveDate::from_ymd_opt(2025, 9, 9)
                    .unwrap()
                    .and_hms_opt(0, 0, 0)
                    .unwrap(),
            )
            .earliest()
            .unwrap()
            .timestamp_millis();
        assert_eq!(chapter_date(Some("September 9, 2025"), NOW), expected);
        assert_eq!(chapter_date(Some("Smarch 9, 2025"), NOW), 0);
    }
}
