use std::sync::LazyLock;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Seoul;
use ext_common::api::{ContentRating, Page, SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static BASE_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("base[href]").ok());
static ID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"id=(\d+)").ok());
static EPISODE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)[\s-]*화").ok());
static VOLUME_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\d+)\s*권").ok());

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn document_base(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Some(selector) = BASE_SELECTOR.as_ref()
        && let Some(element) = document.select(selector).next()
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    collapse_whitespace(&raw)
}

fn jsoup_own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        if let Node::Text(text) = child.value() {
            raw.push_str(text);
        }
    }
    collapse_whitespace(&raw)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    let Some(raw) = element.attr(attribute) else {
        return String::new();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return base.as_str().to_owned();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_owned();
    }
    base.join(trimmed).map_or_default(Into::into)
}

fn content_rating_for(genres: &[String]) -> Option<ContentRating> {
    if genres.iter().any(|genre| genre == "성인") {
        Some(ContentRating::Adults)
    } else {
        None
    }
}

pub(crate) fn parse_manga_list(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector(".manga-card")?;
    let genre_sel = parse_selector(".manga-genre")?;
    let title_sel = parse_selector(".manga-title")?;
    let img_sel = parse_selector("img")?;
    let badge_sel = parse_selector(".up-badge")?;
    let id_re = ID_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("id regex failed to compile".to_owned()))?;

    let mut mangas = Vec::new();
    for card in document.select(&card_sel) {
        let genres: Vec<String> = card
            .select(&genre_sel)
            .next()
            .map(jsoup_text)
            .map_or_default(|text| {
                text.split('/')
                    .map(|part| part.trim().to_owned())
                    .filter(|part| !part.is_empty())
                    .collect()
            });
        let onclick = card.attr("onclick").unwrap_or("");
        let url = id_re
            .captures(onclick)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str().to_owned())
            .ok_or_else(|| SourceError::Other("missing manga id in onclick".to_owned()))?;
        let title = card
            .select(&title_sel)
            .next()
            .map(jsoup_own_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "data-original"));
        let completed = card
            .select(&badge_sel)
            .next()
            .is_some_and(|badge| jsoup_text(badge) == "완결");
        let status = if completed {
            STATUS_COMPLETED
        } else {
            STATUS_ONGOING
        };
        let content_rating = content_rating_for(&genres);
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            status,
            content_rating,
            genres,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn parse_details(
    manga: &SManga,
    document: &Html,
    base: &Url,
) -> Result<SManga, SourceError> {
    let info_sel = parse_selector(".episode-info-inner")?;
    let title_sel = parse_selector(".episode-title")?;
    let genre_sel = parse_selector(".episode-genre")?;
    let thumb_sel = parse_selector(".episode-thumbnail img")?;
    let synopsis_sel = parse_selector(".episode-synopsis")?;

    let info = document
        .select(&info_sel)
        .next()
        .ok_or(SourceError::NotFound)?;
    let title = info
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing episode title".to_owned()))?;
    let genres: Vec<String> = info
        .select(&genre_sel)
        .next()
        .map(jsoup_text)
        .map_or_default(|text| {
            text.split(' ')
                .map(|part| part.strip_prefix('#').unwrap_or(part).to_owned())
                .filter(|part| !part.is_empty())
                .collect()
        });
    let thumbnail_url = info
        .select(&thumb_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let mut desc = MarkdownDescription::default();
    if let Some(synopsis) = info
        .select(&synopsis_sel)
        .next()
        .map(jsoup_text)
        .filter(|text| text != &title)
    {
        desc.description_text(&synopsis);
    }
    let description = desc.build();
    let content_rating = content_rating_for(&genres);

    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        status: manga.status,
        content_rating,
        description,
        genres,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapter_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Seoul
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn f64_to_f32(value: f64) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "chapter_number in SChapter is f32 while parsed episode numbers are f64"
    )]
    let converted = value as f32;
    converted
}

pub(crate) fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector(r#".episode-list a[href*="mview2.php"]"#)?;
    let name_sel = parse_selector(".episode-number")?;
    let date_sel = parse_selector(".episode-date")?;
    let episode_re = EPISODE_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("episode regex failed to compile".to_owned()))?;
    let volume_re = VOLUME_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("volume regex failed to compile".to_owned()))?;

    let links: Vec<ElementRef<'_>> = document.select(&link_sel).collect();
    let mut highest = 0.0_f64;
    let mut offset = 0.0_f64;
    let mut chapters = Vec::with_capacity(links.len());

    for link in links.into_iter().rev() {
        let name = link
            .select(&name_sel)
            .next()
            .map(jsoup_own_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let parsed_number = episode_re
            .captures(&name)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .map(|raw| {
                if raw <= 1.0 && highest - offset > 1.0 {
                    offset = highest;
                }
                let shifted = raw + offset;
                if (shifted - highest - 1.0).abs() < (raw - highest - 1.0).abs() {
                    shifted
                } else {
                    raw
                }
            });
        if let Some(number) = parsed_number {
            highest = highest.max(number);
        }
        let href = abs_url(base, link, "href");
        let parsed_href = Url::parse(&href)
            .map_err(|error| SourceError::Other(format!("invalid chapter url {href}: {error}")))?;
        let id = parsed_href
            .query_pairs()
            .find_map(|(k, v)| (k == "id").then(|| v.into_owned()))
            .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?;
        let volume = volume_re
            .captures(&name)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<i32>().ok())
            .map(|v| v.to_string());
        let date_upload = link
            .select(&date_sel)
            .next()
            .map_or(0, |el| parse_chapter_date(&jsoup_text(el)));
        let chapter_number = parsed_number.map_or(-1.0, f64_to_f32);
        let number = Some(chapter_number_string(parsed_number.unwrap_or(f64::NAN)));
        chapters.push(SChapter {
            url: id,
            name,
            volume,
            chapter_number,
            number,
            date_upload,
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn parse_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector(".fmans_image-view img[data-original]")?;
    let mut pages = Vec::new();
    for (idx, img) in document.select(&img_sel).enumerate() {
        let index = i32::try_from(idx).map_err(|error| SourceError::Other(error.to_string()))?;
        pages.push(Page {
            index,
            url: String::new(),
            image_url: Some(abs_url(base, img, "data-original")),
            music_key: None,
        });
    }
    Ok(pages)
}

pub(crate) fn extract_series_id_from_chapter(document: &Html) -> Result<String, SourceError> {
    let sel = parse_selector("#cookies_toonnum")?;
    let input = document.select(&sel).next().ok_or(SourceError::NotFound)?;
    let value = input.attr("value").unwrap_or("").trim();
    if value.is_empty() {
        return Err(SourceError::NotFound);
    }
    Ok(value.to_owned())
}
