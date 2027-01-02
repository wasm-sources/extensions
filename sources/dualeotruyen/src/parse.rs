use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::Response;
use ext_common::api::{ContentRating, MangaStats, MangasPage, SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::comic_type_language;
use percent_encoding::percent_decode_str;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::filters::GenreOption;

const VN_OFFSET_SECS: i32 = 7 * 3600;
const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
const MINUTE_MS: i64 = 60_000;

static RELATIVE_DATE_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+) (phút|giờ|ngày) trước").ok());

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn text_of(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_url(base: &str, href: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Some(trimmed.to_owned());
    }
    let base = Url::parse(base).ok()?;
    base.join(trimmed).ok().map(String::from)
}

fn decoded_path(base: &str, href: &str) -> Option<String> {
    let full = resolve_url(base, href)?;
    let parsed = Url::parse(&full).ok()?;
    let decoded = percent_decode_str(parsed.path()).decode_utf8_lossy();
    let trimmed = decoded.trim_start_matches('/');
    Some(format!("/{trimmed}"))
}

fn encoded_path(base: &str, href: &str) -> Option<String> {
    let full = resolve_url(base, href)?;
    let parsed = Url::parse(&full).ok()?;
    Some(parsed.path().to_owned())
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}

pub(crate) fn parse_manga_list(response: &Response) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(&response.text());
    let item_sel = selector(".box_list .li_truyen")?;
    let link_sel = selector("a[href*='/truyen-tranh/']")?;
    let name_sel = selector(".name")?;
    let img_sel = selector(".img img")?;
    let next_sel = selector(".pagination a.next")?;

    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let Some(heading) = link.select(&name_sel).next() else {
            continue;
        };
        let Some(path) = link
            .value()
            .attr("href")
            .and_then(|href| decoded_path(&response.url, href))
        else {
            continue;
        };
        let thumbnail_url = link
            .select(&img_sel)
            .next()
            .and_then(|img| img.value().attr("data-src"))
            .and_then(|src| resolve_url(&response.url, src));
        mangas.push(SManga {
            url: path,
            title: Some(text_of(heading)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn info_item(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let sel = selector(".info-item")?;
    let prefix = format!("{label}:");
    for element in doc.select(&sel) {
        let own_text: String = element
            .children()
            .filter_map(|child| child.value().as_text())
            .map(|text| text.text.as_ref())
            .collect();
        if own_text.contains(&prefix) {
            let full = text_of(element);
            let value = full
                .split_once(':')
                .map(|(_, rest)| rest.trim())
                .filter(|rest| !rest.is_empty())
                .map(str::to_owned);
            return Ok(value);
        }
    }
    Ok(None)
}

fn parse_status(status_text: Option<&str>) -> i32 {
    let Some(normalized) = status_text.map(str::to_lowercase) else {
        return 0;
    };
    if normalized.contains("hoàn thành") || normalized.contains("full") {
        2
    } else {
        i32::from(normalized.contains("đang cập nhật"))
    }
}

pub(crate) fn parse_details(
    doc: &Html,
    page_url: &str,
    manga_url: &str,
) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector(".box_info_right h1")?)
        .next()
        .map(text_of)
        .ok_or_else(|| SourceError::Other("missing manga title".into()))?;
    let alt_titles: Vec<String> = info_item(doc, "Tên Khác")?.map_or_default(|raw| {
        raw.split([',', ';'])
            .map(|part| part.trim().to_owned())
            .filter(|part| !part.is_empty())
            .collect()
    });
    let views = info_item(doc, "Lượt xem")?.and_then(|value| parse_count(&value));
    let followers = info_item(doc, "Lượt theo dõi")?.and_then(|value| parse_count(&value));
    let genres: Vec<String> = doc
        .select(&selector(".list-tag-story a")?)
        .map(text_of)
        .collect();
    let mut langs: Vec<&'static str> = genres
        .iter()
        .filter_map(|genre| comic_type_language(genre))
        .collect();
    langs.sort_unstable();
    langs.dedup();
    let original_language = if langs.len() == 1 {
        langs.first().map(|lang| (*lang).to_owned())
    } else {
        None
    };
    let content_rating = genres
        .iter()
        .any(|genre| genre == "18+" || genre == "Hentai")
        .then_some(ContentRating::Adults);
    let description = doc
        .select(&selector(".story-detail-info")?)
        .next()
        .and_then(|el| {
            let mut md = MarkdownDescription::default();
            md.description_html(&el.inner_html(), page_url, false);
            md.build()
        });
    let status = parse_status(info_item(doc, "Tình trang")?.as_deref());
    let thumbnail_url = doc
        .select(&selector(".box_info_left .img img")?)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| resolve_url(page_url, src));

    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        description,
        genres,
        original_language,
        content_rating,
        stats: MangaStats {
            views,
            followers,
            likes: None,
        },
        status,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_fixed_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%d/%m/%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(VN_OFFSET_SECS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_date(date: Option<&str>, now_ms: i64) -> i64 {
    let Some(raw) = date.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    if let Some(caps) = RELATIVE_DATE_REGEX
        .as_ref()
        .and_then(|regex| regex.captures(raw))
        && let (Some(amount), Some(unit)) = (
            caps.get(1).and_then(|m| m.as_str().parse::<i64>().ok()),
            caps.get(2).map(|m| m.as_str()),
        )
    {
        let delta = match unit {
            "phút" => amount.saturating_mul(MINUTE_MS),
            "giờ" => amount.saturating_mul(HOUR_MS),
            _ => amount.saturating_mul(DAY_MS),
        };
        return now_ms.saturating_sub(delta);
    }
    parse_fixed_date(raw)
}

pub(crate) fn parse_chapters(
    doc: &Html,
    page_url: &str,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let scanlators: Vec<String> = info_item(doc, "Nhóm dịch")?.into_iter().collect();
    let item_sel = selector(".chapter-item")?;
    let link_sel = selector(".chap_name a")?;
    let date_sel = selector(".chap_update")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let Some(path) = link
            .value()
            .attr("href")
            .and_then(|href| decoded_path(page_url, href))
        else {
            continue;
        };
        let date_text = item.select(&date_sel).next().map(text_of);
        chapters.push(SChapter {
            url: path,
            name: text_of(link),
            scanlators: scanlators.clone(),
            date_upload: parse_date(date_text.as_deref(), now_ms),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_genres(response: &Response) -> Result<Vec<GenreOption>, SourceError> {
    let doc = Html::parse_document(&response.text());
    let link_sel = selector(".main_menu .sub_menu a[href*='/the-loai/']")?;
    let mut seen = HashSet::new();
    let mut genres = Vec::new();
    for element in doc.select(&link_sel) {
        let name = text_of(element);
        if name.is_empty() {
            continue;
        }
        let Some(uri_part) = element
            .value()
            .attr("href")
            .and_then(|href| encoded_path(&response.url, href))
        else {
            continue;
        };
        if seen.insert(uri_part.clone()) {
            genres.push(GenreOption { name, uri_part });
        }
    }
    Ok(genres)
}
