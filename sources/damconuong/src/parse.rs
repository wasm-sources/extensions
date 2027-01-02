use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::Response;
use ext_common::api::{
    ChapterStats, ContentRating, ExtraInfo, MangaRating, MangaStats, MangasPage, SChapter, SManga,
    SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{comic_type_language, rating_from_scale};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::filters::GenreOption;

const VN_OFFSET_SECS: i32 = 7 * 3600;
const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
const MINUTE_MS: i64 = 60_000;
const SECOND_MS: i64 = 1_000;

static NUMBER_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());
static GENRE_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"toggleGenre\('([^']+)'\)").ok());

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn text_of(element: ElementRef<'_>) -> String {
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

fn url_path(base: &str, href: &str) -> Option<String> {
    let full = resolve_url(base, href)?;
    let parsed = Url::parse(&full).ok()?;
    Some(parsed.path().to_owned())
}

pub(crate) fn is_login_required(text: &str) -> bool {
    let lower = text.to_lowercase();
    text.contains("\"code\":\"login_required\"")
        || lower.contains("login required")
        || lower.contains("yêu cầu đăng nhập")
}

pub(crate) fn parse_count(text: &str) -> Option<i64> {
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
    let card_sel = selector(".manga-vertical")?;
    let h3_link_sel = selector("h3 a")?;
    let fallback_link_sel = selector("a[href*='/truyen/']")?;
    let img_sel = selector(".cover-frame img, img")?;
    let next_sel = selector("nav[aria-label='Pagination'] a[aria-label='Next']")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let Some(link) = card
            .select(&h3_link_sel)
            .next()
            .or_else(|| card.select(&fallback_link_sel).next())
        else {
            continue;
        };
        let Some(href) = link.value().attr("href").filter(|href| !href.is_empty()) else {
            continue;
        };
        let Some(slug) = url_path(&response.url, href) else {
            continue;
        };
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| resolve_url(&response.url, src))
            .filter(|url| !url.is_empty());
        mangas.push(SManga {
            url: slug,
            title: Some(text_of(link)),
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

fn rail_values(doc: &Html, label: &str, item_css: &str) -> Result<Vec<String>, SourceError> {
    let dt_sel = selector(".md-rail dt")?;
    let item_sel = selector(item_css)?;
    let mut values = Vec::new();
    for dt in doc.select(&dt_sel) {
        if !text_of(dt).contains(label) {
            continue;
        }
        let Some(dd) = dt
            .next_siblings()
            .filter_map(ElementRef::wrap)
            .find(|el| el.value().name().eq_ignore_ascii_case("dd"))
        else {
            continue;
        };
        for item in dd.select(&item_sel) {
            let value = text_of(item);
            if !value.is_empty() {
                values.push(value);
            }
        }
    }
    Ok(values)
}

pub(crate) fn scanlators_from_html(doc: &Html) -> Result<Vec<String>, SourceError> {
    let raw = rail_values(doc, "Nhóm dịch", "a.md-chip, span")?;
    let mut seen = HashSet::new();
    Ok(raw
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect())
}

fn parse_rating(doc: &Html) -> Result<Option<MangaRating>, SourceError> {
    let li_sel = selector("ul.md-stats li")?;
    let sr_sel = selector(".sr-only")?;
    let strong_sel = selector("strong")?;
    let span_sel = selector("span")?;
    for li in doc.select(&li_sel) {
        let has_label = li
            .select(&sr_sel)
            .any(|el| text_of(el).contains("Đánh giá"));
        if !has_label {
            continue;
        }
        let Some(score) = li
            .select(&strong_sel)
            .next()
            .and_then(|el| text_of(el).replace(',', ".").parse::<f64>().ok())
        else {
            return Ok(None);
        };
        let votes = li
            .select(&span_sel)
            .filter(|el| text_of(*el).contains("lượt"))
            .last()
            .and_then(|el| parse_count(&text_of(el)))
            .and_then(|count| i32::try_from(count).ok());
        return Ok(rating_from_scale(score, 5.0, votes));
    }
    Ok(None)
}

fn parse_stat(doc: &Html, label: &str) -> Result<Option<i64>, SourceError> {
    let li_sel = selector("ul.md-stats li")?;
    let strong_sel = selector("strong")?;
    for li in doc.select(&li_sel) {
        let is_latest = li.value().classes().any(|class| class == "md-stat-latest");
        if is_latest || !text_of(li).contains(label) {
            continue;
        }
        return Ok(li
            .select(&strong_sel)
            .next()
            .and_then(|el| parse_count(&text_of(el))));
    }
    Ok(None)
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    if doc.select(&selector(".md-badge-done")?).next().is_some() {
        return Ok(2);
    }
    let badge_text = doc
        .select(&selector(".md-badge")?)
        .next()
        .map_or_default(text_of)
        .to_lowercase();
    if badge_text.contains("hoàn thành") {
        return Ok(2);
    }
    if doc.select(&selector(".md-badge-ongoing")?).next().is_some()
        || badge_text.contains("đang tiến hành")
    {
        return Ok(1);
    }
    Ok(0)
}

pub(crate) fn parse_details(
    doc: &Html,
    page_url: &str,
    manga_url: &str,
) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.md-title, h1")?)
        .next()
        .map(text_of)
        .ok_or_else(|| SourceError::Other("missing manga title".into()))?;
    let mut seen_alt = HashSet::new();
    let alt_titles: Vec<String> = doc
        .select(&selector("p.md-alt")?)
        .next()
        .map_or_default(text_of)
        .split(['/', '|'])
        .map(|part| part.trim().to_owned())
        .filter(|part| {
            !part.is_empty() && !part.eq_ignore_ascii_case(&title) && seen_alt.insert(part.clone())
        })
        .collect();
    let thumbnail_url = doc
        .select(&selector(".md-cover img, .cover-frame img")?)
        .next()
        .and_then(|img| img.value().attr("src"))
        .and_then(|src| resolve_url(page_url, src))
        .filter(|url| !url.is_empty())
        .or_else(|| {
            doc.select(&selector("meta[property='og:image']").ok()?)
                .next()
                .and_then(|meta| meta.value().attr("content"))
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_owned)
        });
    let description = doc
        .select(&selector(".md-synopsis p[x-ref='text'], .md-synopsis p")?)
        .next()
        .and_then(|el| {
            let mut md = MarkdownDescription::default();
            md.description_text(&text_of(el));
            md.build()
        });
    let authors = rail_values(doc, "Tác giả", "a, span")?;
    let artists = rail_values(doc, "Họa sĩ", "a, span")?;
    let mut genres: Vec<String> = doc
        .select(&selector(".md-rail-genres a.md-chip")?)
        .map(text_of)
        .collect();
    if genres.is_empty() {
        genres = rail_values(doc, "Thể loại", "a.md-chip")?;
    }
    let original_language = doc
        .select(&selector(".md-badge-plain")?)
        .next()
        .and_then(|el| comic_type_language(&text_of(el)))
        .map(str::to_owned);
    let scanlators = scanlators_from_html(doc)?;
    let extra_info = if scanlators.is_empty() {
        Vec::new()
    } else {
        vec![ExtraInfo {
            label: "Nhóm dịch".into(),
            value: scanlators.join(", "),
        }]
    };
    let views = parse_stat(doc, "lượt xem")?;
    let followers = parse_stat(doc, "theo dõi")?;
    let stats = MangaStats {
        views,
        followers,
        likes: None,
    };

    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        description,
        author: (!authors.is_empty()).then(|| authors.join(", ")),
        artist: (!artists.is_empty()).then(|| artists.join(", ")),
        genres,
        original_language,
        content_rating: Some(ContentRating::Adults),
        rating: parse_rating(doc)?,
        stats,
        extra_info,
        status: parse_status(doc)?,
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

pub(crate) fn parse_relative_date(date_str: Option<&str>, now_ms: i64) -> i64 {
    let Some(raw) = date_str.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    let lower = raw.to_lowercase();
    if lower.contains("vừa xong") || lower.contains("vừa đăng") || lower.contains("hôm nay")
    {
        return now_ms;
    }
    if lower.contains("hôm qua") {
        return now_ms.saturating_sub(DAY_MS);
    }
    let Some(number) = NUMBER_REGEX
        .as_ref()
        .and_then(|regex| regex.find(raw))
        .and_then(|matched| matched.as_str().parse::<i64>().ok())
    else {
        return parse_fixed_date(raw);
    };
    let delta = if raw.contains("giây") {
        number.saturating_mul(SECOND_MS)
    } else if raw.contains("phút") {
        number.saturating_mul(MINUTE_MS)
    } else if raw.contains("giờ") {
        number.saturating_mul(HOUR_MS)
    } else if raw.contains("ngày") {
        number.saturating_mul(DAY_MS)
    } else if raw.contains("tuần") {
        number.saturating_mul(7).saturating_mul(DAY_MS)
    } else if raw.contains("tháng") {
        number.saturating_mul(30).saturating_mul(DAY_MS)
    } else if raw.contains("năm") {
        number.saturating_mul(365).saturating_mul(DAY_MS)
    } else {
        return parse_fixed_date(raw);
    };
    now_ms.saturating_sub(delta)
}

pub(crate) fn parse_chapters(
    doc: &Html,
    page_url: &str,
    scanlators: &[String],
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("ul#md-chapter-list li a.md-ch, a.md-ch")?;
    let title_sel = selector(".md-ch-title")?;
    let date_sel = selector(".md-ch-meta span")?;
    let views_sel = selector(".md-ch-views")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let Some(href) = link.value().attr("href") else {
            continue;
        };
        let Some(path) = url_path(page_url, href) else {
            continue;
        };
        let name = link
            .select(&title_sel)
            .next()
            .map_or_else(|| text_of(link), text_of);
        let date_text = link.select(&date_sel).next().map(text_of);
        let views = link
            .select(&views_sel)
            .next()
            .and_then(|el| parse_count(&text_of(el)));
        chapters.push(SChapter {
            url: path,
            name,
            scanlators: scanlators.to_vec(),
            date_upload: parse_relative_date(date_text.as_deref(), now_ms),
            stats: ChapterStats { views, likes: None },
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_genres(html: &str) -> Result<Vec<GenreOption>, SourceError> {
    let doc = Html::parse_document(html);
    let btn_sel = selector("button")?;
    let Some(regex) = GENRE_REGEX.as_ref() else {
        return Ok(Vec::new());
    };
    let mut seen = HashSet::new();
    let mut genres = Vec::new();
    for button in doc.select(&btn_sel) {
        let click = button
            .value()
            .attr("@click")
            .filter(|val| !val.is_empty())
            .or_else(|| button.value().attr("x-on:click"))
            .unwrap_or_default();
        let Some(id) = regex
            .captures(click)
            .and_then(|caps| caps.get(1))
            .and_then(|matched| matched.as_str().parse::<i32>().ok())
        else {
            continue;
        };
        let name = text_of(button);
        if name.is_empty() || !seen.insert(id) {
            continue;
        }
        genres.push(GenreOption { id, name });
    }
    Ok(genres)
}
