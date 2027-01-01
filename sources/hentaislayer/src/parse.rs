use chrono::{DateTime, Months, Utc};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use url::Url;

use crate::filters::FilterData;
use crate::html::{abs_attr, css, img_attr, own_text, path_and_query, text, text_without};

const DAY_MS: i64 = 86_400_000;
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

pub(crate) struct SeriesPage {
    pub manga: SManga,
    pub chapters: Vec<SChapter>,
    pub more: bool,
}

pub(crate) fn missing() -> SourceError {
    SourceError::Other("element not found".into())
}

pub(crate) fn listing(raw: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(raw);
    let mangas = document
        .select(&css("div#card-real")?)
        .map(|card| entry(base, card))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: has(
            &document,
            "ul.pagination > li:last-child:not(.pagination-disabled)",
        )?,
    })
}

pub(crate) fn series(raw: &str, base: &Url, now: i64) -> Result<SeriesPage, SourceError> {
    let document = Html::parse_document(raw);
    let manga = details(&document, base)?;
    let (chapters, more) = chapter_list(&document, base, now)?;
    Ok(SeriesPage {
        manga,
        chapters,
        more,
    })
}

pub(crate) fn chapter_page(
    raw: &str,
    base: &Url,
    now: i64,
) -> Result<(Vec<SChapter>, bool), SourceError> {
    chapter_list(&Html::parse_document(raw), base, now)
}

pub(crate) fn pages(raw: &str, base: &Url) -> Result<Vec<Page>, SourceError> {
    let document = Html::parse_document(raw);
    Ok(document
        .select(&css("div#chapter-container > img")?)
        .zip(0..)
        .map(|(img, index)| Page {
            index,
            url: String::new(),
            image_url: Some(img_attr(base, img)),
            music_key: None,
        })
        .collect())
}

pub(crate) fn filter_data(raw: &str) -> Result<FilterData, SourceError> {
    let document = Html::parse_document(raw);
    Ok(FilterData {
        types: options(&document, "select[name=\"type\"] > option")?,
        statuses: options(&document, "select[name=\"status\"] > option")?,
        genres: genre_options(&document)?,
    })
}

fn entry(base: &Url, card: ElementRef<'_>) -> Result<SManga, SourceError> {
    let link = child(card, "a")?;
    Ok(SManga {
        url: path_and_query(&abs_attr(base, link, "href")),
        title: Some(text(child(card, "h2.text-sm")?)),
        thumbnail_url: card
            .select(&css("img")?)
            .next()
            .map(|img| img_attr(base, img)),
        ..SManga::default()
    })
}

fn details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let main = document
        .select(&css("main > section > div")?)
        .next()
        .ok_or_else(missing)?;
    let title = child(main, "div.flex > h1, div.flex > h2")?;
    let mut genres = main
        .select(&css("div.flex > a.inline-block")?)
        .map(text)
        .collect::<Vec<_>>();
    let buttons = document
        .select(&css(
            "div#buttons + div.hidden, div:has(> div#buttons) + div.flex",
        )?)
        .next();
    let mut manga = SManga {
        title: Some(own_text(title)),
        thumbnail_url: main
            .select(&css("div.relative img")?)
            .next()
            .map(|img| img_attr(base, img)),
        description: Some(description(document, main)?),
        initialized: true,
        ..SManga::default()
    };
    if let Some(buttons) = buttons {
        manga.status = parse_status(
            info(buttons, "Status")?
                .or(info(buttons, "Statut")?)
                .as_deref(),
        );
        manga.artist = remove_placeholder(
            info(buttons, "Artist")?
                .or(info(buttons, "المؤلف")?)
                .or(info(buttons, "Artiste")?),
        );
        manga.author = remove_placeholder(
            info(buttons, "Author")?
                .or(info(buttons, "الرسام")?)
                .or(info(buttons, "Auteur")?),
        );
        if let Some(kind) = info(buttons, "Type")?.or(info(buttons, "النوع")?) {
            genres.insert(0, kind);
        }
    }
    manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
    Ok(manga)
}

fn description(document: &Html, main: ElementRef<'_>) -> Result<String, SourceError> {
    let mut description = String::new();
    let block = document
        .select(&css("p#description")?)
        .next()
        .and_then(|paragraph| paragraph.parent())
        .and_then(ElementRef::wrap);
    if let Some(block) = block {
        description.push_str(&text_without(block, is_removed_from_description));
    }
    let alternative = child_opt(
        main,
        "div.flex > h1 + div > span.text-sm, div.flex > h2 + div > span.text-sm",
    )?
    .map(text)
    .filter(|title| !title.is_empty());
    if let Some(alternative) = alternative {
        description.push_str("\n\nAlternative Title: ");
        description.push_str(&alternative);
    }
    Ok(description.trim().to_owned())
}

fn is_removed_from_description(element: ElementRef<'_>) -> bool {
    let name = element.value().name();
    let is_label = name == "span"
        && element
            .value()
            .has_class("font-semibold", scraper::CaseSensitivity::CaseSensitive);
    is_label || element.value().id() == Some("show-more")
}

fn chapter_list(
    document: &Html,
    base: &Url,
    now: i64,
) -> Result<(Vec<SChapter>, bool), SourceError> {
    let chapters = document
        .select(&css("div#chapters-list > a[href]")?)
        .map(|link| chapter(base, link, now))
        .collect::<Result<Vec<_>, _>>()?;
    let more = has(
        document,
        "ul.pagination > li:last-child:not(.pagination-disabled)",
    )?;
    Ok((chapters, more))
}

fn chapter(base: &Url, link: ElementRef<'_>, now: i64) -> Result<SChapter, SourceError> {
    let name = own_text(child(link, "#item-title, span")?);
    let uploaded = child_opt(link, "span.text-gray-500")?.map(text);
    Ok(SChapter {
        url: path_and_query(&abs_attr(base, link, "href")),
        name,
        date_upload: relative_date(uploaded.as_deref(), now),
        ..SChapter::default()
    })
}

fn info(element: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let label = label.to_lowercase();
    for paragraph in element.select(&css("p")?) {
        let labelled = paragraph
            .select(&css("span")?)
            .any(|span| own_text(span).to_lowercase().contains(&label));
        if !labelled {
            continue;
        }
        if let Some(value) = paragraph.select(&css("span.capitalize")?).next() {
            return Ok(Some(own_text(value)));
        }
    }
    Ok(None)
}

fn remove_placeholder(value: Option<String>) -> Option<String> {
    value.filter(|value| value != "-")
}

fn parse_status(value: Option<&str>) -> i32 {
    let Some(value) = value.map(str::to_lowercase) else {
        return STATUS_UNKNOWN;
    };
    let any = |words: &[&str]| words.iter().any(|word| value.contains(word));
    if any(&["ongoing", "مستمر", "en cours"]) {
        STATUS_ONGOING
    } else if any(&["dropped", "cancelled", "متوقف"]) {
        STATUS_CANCELLED
    } else if any(&["completed", "مكتمل", "terminé"]) {
        STATUS_COMPLETED
    } else if any(&["hiatus"]) {
        STATUS_ON_HIATUS
    } else {
        STATUS_UNKNOWN
    }
}

fn relative_date(text: Option<&str>, now: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Some(number) = first_number(text) else {
        return 0;
    };
    let lower = text.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let raw_any = |words: &[&str]| words.iter().any(|word| text.contains(word));
    let back = |unit_ms: i64| now.saturating_sub(number.saturating_mul(unit_ms));
    if any(&["detik", "segundo", "second", "วินาที"]) {
        back(1_000)
    } else if any(&["menit", "dakika", "min", "minute", "minuto", "นาที", "دقائق"]) {
        back(60_000)
    } else if any(&[
        "jam",
        "saat",
        "heure",
        "hora",
        "hour",
        "ชั่วโมง",
        "giờ",
        "ore",
        "ساعة",
        "小时",
    ]) {
        back(3_600_000)
    } else if any(&[
        "hari",
        "gün",
        "jour",
        "día",
        "dia",
        "day",
        "วัน",
        "ngày",
        "giorni",
        "أيام",
        "天",
    ]) {
        back(DAY_MS)
    } else if any(&["week", "sema"]) {
        back(7 * DAY_MS)
    } else if raw_any(&["month", "mes"]) {
        calendar_back(now, number, 1)
    } else if raw_any(&["year", "año"]) {
        calendar_back(now, number, 12)
    } else {
        0
    }
}

fn calendar_back(now: i64, number: i64, months_per_unit: i64) -> i64 {
    let months = u32::try_from(number.saturating_mul(months_per_unit)).unwrap_or(u32::MAX);
    DateTime::<Utc>::from_timestamp_millis(now)
        .and_then(|date| date.checked_sub_months(Months::new(months)))
        .map_or(0, |date| date.timestamp_millis())
}

fn first_number(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn options(document: &Html, selector: &str) -> Result<Vec<(String, String)>, SourceError> {
    Ok(document
        .select(&css(selector)?)
        .map(|option| {
            (
                own_text(option),
                option.value().attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

fn genre_options(document: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let mut genres = Vec::new();
    for row in document.select(&css("div.grid > div.flex")?) {
        let has_genre_input = row.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "input" && child.value().attr("name") == Some("genre[]")
        });
        if !has_genre_input {
            continue;
        }
        let label = row.select(&css("label")?).next().map(own_text);
        let value = row
            .select(&css("input")?)
            .next()
            .and_then(|input| input.value().attr("value"));
        if let (Some(label), Some(value)) = (label, value) {
            genres.push((label, value.to_owned()));
        }
    }
    Ok(genres)
}

fn child<'a>(element: ElementRef<'a>, selector: &str) -> Result<ElementRef<'a>, SourceError> {
    child_opt(element, selector)?.ok_or_else(missing)
}

fn child_opt<'a>(
    element: ElementRef<'a>,
    selector: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(element.select(&css(selector)?).next())
}

fn has(document: &Html, selector: &str) -> Result<bool, SourceError> {
    Ok(document.select(&css(selector)?).next().is_some())
}
