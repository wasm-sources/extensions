use chrono::{DateTime, Months, Utc};
use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::html::{absolute, first_text, jsoup_text, own_text, selector};
use crate::ticket::{ReaderTicket, reader_ticket_json};

const SECOND_MS: i64 = 1_000;
const MINUTE_MS: i64 = 60 * SECOND_MS;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
const WEEK_MS: i64 = 7 * DAY_MS;

#[derive(Deserialize)]
pub(crate) struct ChaptersResponse {
    pub chapters: Vec<ChapterItem>,
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterItem {
    pub number: String,
    pub title: String,
    pub published_at: Option<String>,
    pub is_locked: bool,
}

pub(crate) struct Directory {
    pub mangas: Vec<SManga>,
    pub has_next_page: bool,
    pub genres: Vec<String>,
}

pub(crate) struct ReaderPage {
    pub images: Vec<String>,
    pub ticket: Option<ReaderTicket>,
}

fn smanga(url: String) -> SManga {
    SManga {
        url,
        title: None,
        thumbnail_url: None,
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn directory(document: &Html, base: &Url) -> Result<Directory, SourceError> {
    let cards = selector("a.directory-card")?;
    let kind = selector(".directory-type")?;
    let title = selector("h3")?;
    let image = selector("img")?;
    let mangas = document
        .select(&cards)
        .filter(|card| card.select(&kind).next().map(jsoup_text).as_deref() != Some("novela"))
        .filter_map(|card| manga_card(card, base, &title, &image))
        .collect();
    let next = selector("a[aria-label='Página siguiente']")?;
    let genre_inputs = selector("input[name='generos[]']")?;
    let genres = document
        .select(&genre_inputs)
        .map(|input| input.value().attr("value").unwrap_or_default().to_owned())
        .collect();
    Ok(Directory {
        mangas,
        has_next_page: document.select(&next).next().is_some(),
        genres,
    })
}

fn manga_card(
    card: ElementRef<'_>,
    base: &Url,
    title: &Selector,
    image: &Selector,
) -> Option<SManga> {
    let href = card.value().attr("href")?;
    let id = base
        .join(href)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == "id")?
        .1
        .into_owned();
    let title = card.select(title).next().map(jsoup_text)?;
    let thumbnail = card
        .select(image)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| absolute(base, src));
    Some(SManga {
        title: Some(title),
        thumbnail_url: thumbnail,
        ..smanga(format!("/manga.php?id={id}"))
    })
}

pub(crate) fn details(url: &str, document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = first_text(document.root_element(), "h1.blood-title")?
        .ok_or_else(|| SourceError::Other("manga page has no title".to_owned()))?;
    let thumbnail = document
        .select(&selector("div.cultivation-panel img")?)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| absolute(base, src));
    let mut markdown = MarkdownDescription::default();
    if let Some(synopsis) = document.select(&selector("#mangaSynopsis")?).next() {
        markdown.description_text(&own_text(synopsis));
    }
    let genres: Vec<String> = document
        .select(&selector("a[href*='directorio.php?genero=']")?)
        .map(jsoup_text)
        .collect();
    let status_text = first_text(document.root_element(), "span.status-badge")?
        .unwrap_or_default()
        .to_lowercase();
    let status = match status_text.as_str() {
        "en emisión" => 1,
        "finalizado" => 2,
        "pausado" | "hiatus" => 6,
        _ => 0,
    };
    Ok(SManga {
        title: Some(title),
        thumbnail_url: thumbnail,
        description: markdown.build(),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        ..smanga(url.to_owned())
    })
}

pub(crate) fn manga_id(document: &Html) -> Result<String, SourceError> {
    document
        .select(&selector("[data-manga-id]")?)
        .next()
        .map(|element| attr(element, "data-manga-id").to_owned())
        .ok_or_else(|| SourceError::Other("manga page has no manga id".to_owned()))
}

fn attr<'a>(element: ElementRef<'a>, key: &str) -> &'a str {
    element.value().attr(key).unwrap_or_default()
}

pub(crate) fn chapter(slug: &str, item: &ChapterItem, now: i64) -> SChapter {
    let number = two_decimals(&item.number);
    let name = if item.title.is_empty() {
        format!("Capítulo {}", item.number)
    } else {
        item.title.clone()
    };
    SChapter {
        url: format!("/leer/{slug}/capitulo-{number}"),
        name,
        number: item
            .number
            .parse::<f64>()
            .ok()
            .map(ext_common::metadata::chapter_number_string),
        chapter_number: item.number.parse().unwrap_or(0.0),
        scanlator: None,
        date_upload: relative_date(item.published_at.as_deref(), now),
        memo: Map::new(),
        ..Default::default()
    }
}

fn two_decimals(number: &str) -> String {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    format!("{whole}.{fraction:0<2}")
}

pub(crate) fn reader(body: &str, base: &Url) -> Result<ReaderPage, SourceError> {
    let document = Html::parse_document(body);
    let images = document
        .select(&selector("img.reader-page-image")?)
        .map(|img| match img.value().attr("data-src") {
            Some(src) if !src.is_empty() => absolute(base, src).unwrap_or_default(),
            _ => String::new(),
        })
        .collect();
    let mut ticket = None;
    for script in document.select(&selector("script")?) {
        let text: String = script.text().collect();
        if let Some(json) = reader_ticket_json(&text) {
            ticket = Some(
                serde_json::from_str(json)
                    .map_err(|error| SourceError::Other(error.to_string()))?,
            );
            break;
        }
    }
    Ok(ReaderPage { images, ticket })
}

#[derive(Clone, Copy)]
enum Unit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

fn unit(lower: &str) -> Option<Unit> {
    if lower.contains("segundo") {
        Some(Unit::Second)
    } else if lower.contains("minuto") {
        Some(Unit::Minute)
    } else if lower.contains("hora") {
        Some(Unit::Hour)
    } else if lower.contains("día") || lower.contains("dia") {
        Some(Unit::Day)
    } else if lower.contains("semana") {
        Some(Unit::Week)
    } else if lower.contains("mes") {
        Some(Unit::Month)
    } else if lower.contains("año") {
        Some(Unit::Year)
    } else {
        None
    }
}

fn first_number(lower: &str) -> i64 {
    let digits: String = lower
        .chars()
        .skip_while(|character| !character.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or(1)
}

pub(crate) fn relative_date(text: Option<&str>, now: i64) -> i64 {
    let Some(lower) = text.map(str::to_lowercase) else {
        return 0;
    };
    match lower.as_str() {
        "hoy" => now,
        "ayer" => now - DAY_MS,
        _ if !lower.contains("hace") => 0,
        _ => unit(&lower).map_or(0, |unit| subtract(now, first_number(&lower), unit)),
    }
}

fn subtract(now: i64, amount: i64, unit: Unit) -> i64 {
    match unit {
        Unit::Second => now - amount * SECOND_MS,
        Unit::Minute => now - amount * MINUTE_MS,
        Unit::Hour => now - amount * HOUR_MS,
        Unit::Day => now - amount * DAY_MS,
        Unit::Week => now - amount * WEEK_MS,
        Unit::Month => shift_months(now, amount),
        Unit::Year => shift_months(now, amount * 12),
    }
}

fn shift_months(now: i64, months: i64) -> i64 {
    let months = u32::try_from(months).unwrap_or(0);
    DateTime::<Utc>::from_timestamp_millis(now)
        .and_then(|date| date.checked_sub_months(Months::new(months)))
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn relative_dates_step_back_from_now() {
        assert_eq!(relative_date(Some("Hoy"), NOW), NOW);
        assert_eq!(relative_date(Some("ayer"), NOW), NOW - DAY_MS);
        assert_eq!(relative_date(Some("Hace una semana"), NOW), NOW - WEEK_MS);
        assert_eq!(relative_date(Some("Hace 3 horas"), NOW), NOW - 3 * HOUR_MS);
        assert_eq!(relative_date(Some("hace 2 días"), NOW), NOW - 2 * DAY_MS);
    }

    #[test]
    fn unknown_or_missing_dates_are_zero() {
        assert_eq!(relative_date(None, NOW), 0);
        assert_eq!(relative_date(Some("pronto"), NOW), 0);
        assert_eq!(relative_date(Some("hace algo"), NOW), 0);
    }

    #[test]
    fn chapter_numbers_get_two_decimals() {
        assert_eq!(two_decimals("106"), "106.00");
        assert_eq!(two_decimals("12.5"), "12.50");
    }
}
