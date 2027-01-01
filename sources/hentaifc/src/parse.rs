use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{Datelike, Duration, Months};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector};

static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+)\s+(second|minute|hour|day|week|month|year)s?\s+ago").ok());

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("#book_list .wrap_item")?;
    let next_sel = parse_selector("a.next.page-numbers")?;
    let mangas = doc
        .select(&item_sel)
        .map(|element| parse_entry(element, base))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_entry(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = parse_selector("h3.title a")?;
    let link = element
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing entry link".to_owned()))?;
    let href = abs_url(base, link, "href");
    let url = Url::parse(&href).map_or_else(
        |_| href.clone(),
        |parsed| parsed.path().trim_start_matches('/').to_owned(),
    );
    let title = jsoup_text(link).trim().to_owned();
    if title.is_empty() {
        return Err(SourceError::Other(format!("Empty title for entry: {url}")));
    }
    let image_sel = parse_selector(".wrap_img img")?;
    let thumbnail_url = element
        .select(&image_sel)
        .next()
        .map(|img| img.attr("src").unwrap_or("").to_owned())
        .filter(|src| !src.is_empty());
    let genre_sel = parse_selector(".genres a")?;
    let genres: Vec<String> = element.select(&genre_sel).map(jsoup_text).collect();
    let genre = Some(genres.join(", ")).filter(|value| !value.is_empty());
    Ok(SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_details(doc: &Html, mut manga: SManga) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.heading")?;
    let raw_title = doc
        .select(&title_sel)
        .next()
        .map_or_default(jsoup_text)
        .trim()
        .to_owned();
    if raw_title.is_empty() {
        return Err(SourceError::Other(format!("Empty title for {}", manga.url)));
    }
    let authors_sel = parse_selector(".d-cell.value.authors a.author")?;
    let authors: Vec<String> = doc.select(&authors_sel).map(jsoup_text).collect();
    let author = Some(authors.join(", ")).filter(|value| !value.is_empty());
    let genre_sel = parse_selector(r#".genres a[href*="/tag/"]"#)?;
    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    let genre = Some(genres.join(", ")).filter(|value| !value.is_empty());
    let thumb_sel = parse_selector(".thumbs .wrap_item img")?;
    let thumbnail = doc
        .select(&thumb_sel)
        .next()
        .map(|img| non_empty_attr(img, "data-src", "src"))
        .filter(|value| !value.is_empty());
    if manga.thumbnail_url.as_deref().unwrap_or("").is_empty() {
        manga.thumbnail_url = thumbnail;
    }
    manga.title = Some(raw_title);
    manga.artist.clone_from(&author);
    manga.author = author;
    manga.genre = genre;
    manga.status = 2;
    Ok(manga)
}

fn non_empty_attr(element: ElementRef<'_>, first: &str, second: &str) -> String {
    let value = element.attr(first).unwrap_or("");
    if value.is_empty() {
        element.attr(second).unwrap_or("").to_owned()
    } else {
        value.to_owned()
    }
}

pub(crate) fn parse_chapters(
    doc: &Html,
    gallery_url: &str,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let gallery_id = gallery_url.rsplit('/').next().unwrap_or("");
    let date_sel = parse_selector(".d-cell.value.updateAt")?;
    let date_text = doc.select(&date_sel).next().map_or_default(jsoup_text);
    let date = parse_relative_date(&date_text, now_ms);
    let chapter_re = Regex::new(&format!(r"/e/{gallery_id}/c[0-9]+"))
        .map_err(|error| SourceError::Other(format!("invalid chapter pattern: {error}")))?;
    let link_sel = parse_selector(".thumbs .wrap_item a[href]")?;
    let mut seen = HashSet::new();
    let mut chapters = Vec::new();
    for anchor in doc.select(&link_sel) {
        let href = anchor.attr("href").unwrap_or("");
        if !chapter_re.is_match(href) {
            continue;
        }
        let href = href.split(['#', '?']).next().unwrap_or("").to_owned();
        if !seen.insert(href.clone()) {
            continue;
        }
        let Some(number) = href
            .rsplit("/c")
            .next()
            .and_then(|value| value.parse::<f32>().ok())
        else {
            continue;
        };
        let url = Url::parse(&href).map_or_else(
            |_| href.trim_start_matches('/').to_owned(),
            |parsed| parsed.path().trim_start_matches('/').to_owned(),
        );
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "the name uses the integer part, as the original does"
        )]
        let label = number as i32;
        chapters.push(SChapter {
            url,
            name: format!("Chapter {label}"),
            chapter_number: number,
            date_upload: date,
            ..SChapter::default()
        });
    }
    chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
    Ok(chapters)
}

pub(crate) fn parse_page_list(doc: &Html, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
    let chapter_number = chapter.url.rsplit("/c").next().unwrap_or("");
    let item_sel = parse_selector(".thumbs .wrap_item")?;
    let link_sel = parse_selector("a[href]")?;
    let img_sel = parse_selector("img")?;
    let mut images = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(href) = item
            .select(&link_sel)
            .next()
            .and_then(|anchor| anchor.attr("href"))
        else {
            continue;
        };
        let href = href.split(['#', '?']).next().unwrap_or("");
        if href.rsplit("/c").next().unwrap_or("") != chapter_number {
            continue;
        }
        let Some(image) = item
            .select(&img_sel)
            .next()
            .map(|img| non_empty_attr(img, "data-src", "src"))
        else {
            continue;
        };
        if image.is_empty() {
            continue;
        }
        images.push(image);
    }
    Ok(images
        .into_iter()
        .enumerate()
        .map(|(index, image_url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_relative_date(text: &str, now_ms: i64) -> i64 {
    let Some(caps) = RELATIVE_DATE_RE.as_ref().and_then(|re| re.captures(text)) else {
        return 0;
    };
    let Some(amount) = caps
        .get(1)
        .and_then(|group| group.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let Some(unit) = caps.get(2).map(|group| group.as_str()) else {
        return 0;
    };
    let Some(utc) = chrono::DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };
    match unit {
        "second" => (utc - Duration::seconds(amount)).timestamp_millis(),
        "minute" => (utc - Duration::minutes(amount)).timestamp_millis(),
        "hour" => (utc - Duration::hours(amount)).timestamp_millis(),
        "day" => (utc - Duration::days(amount)).timestamp_millis(),
        "week" => (utc - Duration::days(amount * 7)).timestamp_millis(),
        "month" => u32::try_from(amount).map_or(0, |months| {
            utc.checked_sub_months(Months::new(months))
                .map_or(0, |date| date.timestamp_millis())
        }),
        _ => i32::try_from(amount).map_or(0, |years| {
            utc.with_year(utc.year().saturating_sub(years))
                .map_or(0, |date| date.timestamp_millis())
        }),
    }
}

pub(crate) fn search_url(query: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(crate::BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.query_pairs_mut()
        .append_pair("search", query)
        .append_pair("search_by", "title");
    Ok(url.into())
}
