use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{abs_url, jsoup_text, own_text, parse_selector, strip_domain, to_image_url};

const PAGE_NEXT: &str = ".pagination .page-numbers.current + a[href]";
const DEFAULT_CHAPTER_COUNT: &str = "1000";
const DEFAULT_CHAPTER_ORDER: &str = "DESC";

pub(crate) struct Container {
    pub post_id: String,
    pub count: String,
}

pub(crate) struct Button {
    pub paged: String,
    pub order: String,
}

pub(crate) struct Listing {
    pub container: Option<Container>,
    pub chapters: Vec<SChapter>,
    pub next: Option<Button>,
}

pub(crate) struct Details {
    pub manga: SManga,
    pub listing: Listing,
}

pub(crate) fn search_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let entry_sel = parse_selector("div.w-full.h-full:has(a[href*='/manga/'])")?;
    let anchor_sel = parse_selector("a[href*='/manga/']")?;
    let title_sel = parse_selector("h1")?;
    let img_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for entry in doc.select(&entry_sel) {
        let Some(anchor) = entry.select(&anchor_sel).next() else {
            continue;
        };
        let title = match anchor.attr("title") {
            Some(title) if !title.trim().is_empty() => title.to_owned(),
            _ => entry
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?,
        };
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, anchor, "href")),
            title: Some(title),
            thumbnail_url: anchor
                .select(&img_sel)
                .next()
                .and_then(|img| to_image_url(img, base)),
            ..SManga::default()
        });
    }
    let next_sel = parse_selector(PAGE_NEXT)?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

#[derive(Clone, Copy)]
pub(crate) enum DateFormat {
    Numeric,
    PortugueseMonths,
}

pub(crate) fn read_details(
    doc: &Html,
    base: &Url,
    current_page: i32,
    dates: DateFormat,
) -> Result<Details, SourceError> {
    let manga = parse_manga(doc, base)?;
    let listing = read_listing(doc, base, current_page, dates)?;
    Ok(Details { manga, listing })
}

pub(crate) fn read_listing(
    doc: &Html,
    base: &Url,
    current_page: i32,
    dates: DateFormat,
) -> Result<Listing, SourceError> {
    let container_sel = parse_selector("#chapter_list.chapter_list_container")?;
    let entry_sel = parse_selector("li")?;
    let element = doc.select(&container_sel).next();
    let chapters = match element {
        Some(element) => element
            .select(&entry_sel)
            .map(|item| chapter_from(item, base, dates))
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    Ok(Listing {
        container: element.and_then(container_of),
        chapters,
        next: next_button(doc, current_page)?,
    })
}

fn container_of(element: ElementRef<'_>) -> Option<Container> {
    let post_id = element.attr("data-post-id")?.trim();
    if post_id.is_empty() {
        return None;
    }
    let count = element
        .attr("data-count")
        .map(str::trim)
        .filter(|count| !count.is_empty())
        .unwrap_or(DEFAULT_CHAPTER_COUNT);
    Some(Container {
        post_id: post_id.to_owned(),
        count: count.to_owned(),
    })
}

fn next_button(doc: &Html, current_page: i32) -> Result<Option<Button>, SourceError> {
    let sel = parse_selector("button.load-chapters[data-paged]")?;
    for button in doc.select(&sel) {
        let Some(page) = button
            .attr("data-paged")
            .and_then(|value| value.trim().parse::<i32>().ok())
        else {
            continue;
        };
        if page > current_page {
            let order = button
                .attr("data-order")
                .map(str::trim)
                .filter(|order| !order.is_empty())
                .unwrap_or(DEFAULT_CHAPTER_ORDER);
            return Ok(Some(Button {
                paged: page.to_string(),
                order: order.to_owned(),
            }));
        }
    }
    Ok(None)
}

fn parse_manga(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.text-4xl.font-bold.mb-2")?;
    let thumb_sel = parse_selector("img[itemprop=image], [itemprop=image] img")?;
    let genre_sel = parse_selector("[itemprop=genre]")?;
    let desc_sel = parse_selector("div.text-base.leading-relaxed.mb-6.text-muted-foreground")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let genres: Vec<ElementRef<'_>> = doc.select(&genre_sel).collect();
    let status_text = genres
        .first()
        .and_then(|first| first.prev_siblings().find_map(ElementRef::wrap))
        .map(jsoup_text);
    let genre = genres
        .iter()
        .map(|genre| jsoup_text(*genre))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(SManga {
        title: Some(title),
        thumbnail_url: doc
            .select(&thumb_sel)
            .next()
            .and_then(|img| to_image_url(img, base)),
        author: info_value(doc, "Autor(es)")?,
        genre: non_empty(genre),
        description: doc.select(&desc_sel).next().map(jsoup_text),
        status: parse_status(status_text.as_deref()),
        ..SManga::default()
    })
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let item_sel = parse_selector("div.grid.grid-cols-2.gap-4.text-sm.text-gray-600.mb-6 > div")?;
    let strong_sel = parse_selector("strong")?;
    let p_sel = parse_selector("p")?;
    let Some(item) = doc.select(&item_sel).find(|item| {
        item.select(&strong_sel)
            .next()
            .is_some_and(|strong| jsoup_text(strong) == label)
    }) else {
        return Ok(None);
    };
    Ok(item
        .select(&p_sel)
        .next()
        .map(jsoup_text)
        .and_then(non_empty))
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

pub(crate) fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("publishing" | "ongoing" | "em andamento") => 1,
        Some("finished" | "completed" | "concluído" | "concluido" | "finalizado") => 2,
        Some("on hold" | "on-hold" | "hiatus" | "em hiato") => 6,
        Some("cancelled" | "canceled" | "cancelado") => 5,
        _ => 0,
    }
}

fn chapter_from(
    item: ElementRef<'_>,
    base: &Url,
    dates: DateFormat,
) -> Result<SChapter, SourceError> {
    let anchor_sel = parse_selector("a[href]")?;
    let anchor = item
        .select(&anchor_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
    let name = chapter_name(item, anchor)?;
    Ok(SChapter {
        url: strip_domain(&abs_url(base, anchor, "href")),
        chapter_number: chapter_number(&name),
        date_upload: chapter_date(item, dates)?,
        name,
        ..SChapter::default()
    })
}

fn chapter_name(item: ElementRef<'_>, anchor: ElementRef<'_>) -> Result<String, SourceError> {
    let name_sel = parse_selector("span.m-0, span.line-clamp-1")?;
    if let Some(element) = item.select(&name_sel).next() {
        let name = own_or_text(element);
        if !name.is_empty() {
            return Ok(name);
        }
    }
    Ok(own_or_text(anchor))
}

fn own_or_text(element: ElementRef<'_>) -> String {
    let own = own_text(element);
    if own.is_empty() {
        jsoup_text(element)
    } else {
        own
    }
}

fn chapter_number(name: &str) -> f32 {
    let Ok(regex) = Regex::new(r"(\d+(?:[.,]\d+)?)") else {
        return -1.0;
    };
    regex
        .captures(name)
        .and_then(|captures| captures.get(1))
        .map(|number| number.as_str().replace(',', "."))
        .and_then(|number| number.parse::<f32>().ok())
        .unwrap_or(-1.0)
}

fn chapter_date(item: ElementRef<'_>, dates: DateFormat) -> Result<i64, SourceError> {
    let span_sel = parse_selector("span")?;
    let text = item
        .select(&span_sel)
        .last()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    let numeric = match dates {
        DateFormat::Numeric => text,
        DateFormat::PortugueseMonths => text.and_then(|text| portuguese_numeric_date(&text)),
    };
    Ok(numeric.map_or(0, |text| parse_day_month_year(&text)))
}

const PORTUGUESE_MONTHS: [(&str, &str); 12] = [
    ("janeiro", "01"),
    ("fevereiro", "02"),
    ("marco", "03"),
    ("abril", "04"),
    ("maio", "05"),
    ("junho", "06"),
    ("julho", "07"),
    ("agosto", "08"),
    ("setembro", "09"),
    ("outubro", "10"),
    ("novembro", "11"),
    ("dezembro", "12"),
];

fn portuguese_numeric_date(text: &str) -> Option<String> {
    let folded = fold_diacritics(&text.to_lowercase());
    let parts: Vec<&str> = folded.split(" de ").collect();
    let [day, month, year] = parts.as_slice() else {
        return None;
    };
    let day = day.parse::<i32>().ok()?;
    let year = year.parse::<i32>().ok()?;
    let (_, month) = PORTUGUESE_MONTHS.iter().find(|(name, _)| name == month)?;
    Some(format!("{day:02}/{month}/{year}"))
}

fn fold_diacritics(text: &str) -> String {
    text.chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

fn parse_day_month_year(text: &str) -> i64 {
    let parts: Vec<&str> = text.split('/').collect();
    let [day, month, year] = parts.as_slice() else {
        return 0;
    };
    let (Ok(day), Ok(month), Ok(year)) = (
        day.trim().parse::<u32>(),
        month.trim().parse::<u32>(),
        year.trim().parse::<i32>(),
    ) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or(0, |local| local.timestamp_millis())
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector(
        "div.reader-area img#imagech, div.reader-area img[src*='/manga_auto_capitulos/']",
    )?;
    let mut urls: Vec<String> = doc
        .select(&img_sel)
        .filter_map(|img| to_image_url(img, base))
        .collect();
    if urls.is_empty() {
        let regex = Regex::new(r#""image"\s*:\s*"([^"]+)""#)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        urls = regex
            .captures_iter(&doc.html())
            .filter_map(|captures| captures.get(1))
            .map(|url| url.as_str().replace("\\/", "/"))
            .collect();
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect())
}
