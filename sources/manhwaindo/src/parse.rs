use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{DateTime, Duration, Months, Utc};
use ext_common::api::{ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::{comic_type_language, rating_from_scale};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use url::Url;

use crate::html::{
    abs_url, image_url, jsoup_text, own_text, parse_selector, strip_domain, text_or_none,
};
use crate::markdown::MarkdownDescription;

static INITIAL_CHAPTERS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)agcInitialChapters\s*=\s*(\[.*?\]);").ok());
static SERIES_ID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"seriesId:\s*([0-9]+)").ok());
static TOTAL_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"total:\s*([0-9]+)").ok());
static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([0-9]+)\s*([a-z]+)").ok());

#[derive(Debug, Deserialize)]
pub(crate) struct ChapterDto {
    pub id: i64,
    pub url: String,
    pub chapter: String,
    pub time: String,
    #[serde(default)]
    pub date: Option<i64>,
}

pub(crate) struct ChapterScript {
    pub initial: Vec<ChapterDto>,
    pub total: usize,
    pub series_id: Option<String>,
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector("a.bm-card")?;
    let title_sel = parse_selector(".bm-card__title")?;
    let img_sel = parse_selector("img")?;
    let next_sel = parse_selector("nav.bm-pager a.next")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let heading = card
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing .bm-card__title".to_owned()))?;
        let manga = SManga {
            url: strip_domain(&abs_url(base, card, "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: card
                .select(&img_sel)
                .next()
                .and_then(|img| image_url(base, img)),
            ..SManga::default()
        };
        mangas.push(manga);
    }

    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.bm-series__title")?;
    let cover_sel = parse_selector(".bm-series__cover img")?;
    let type_sel = parse_selector(".bm-series__badges .bm-badge:not(.bm-badge--status)")?;
    let status_sel = parse_selector(".bm-series__badges .bm-badge--status")?;
    let chip_sel = parse_selector(".bm-chips a.bm-chip")?;
    let synopsis_sel = parse_selector(".bm-synopsis__body")?;
    let alt_sel = parse_selector(".bm-series__alt")?;

    let heading = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing h1.bm-series__title".to_owned()))?;

    let series_type = doc.select(&type_sel).next().map(jsoup_text);
    let mut seen_genres = HashSet::new();
    let mut genres = Vec::new();
    if let Some(t) = &series_type
        && seen_genres.insert(t.to_lowercase())
    {
        genres.push(t.clone());
    }
    for chip in doc.select(&chip_sel) {
        let text = jsoup_text(chip);
        if seen_genres.insert(text.to_lowercase()) {
            genres.push(text);
        }
    }
    let genre = (!genres.is_empty()).then(|| genres.join(", "));

    let status = match doc
        .select(&status_sel)
        .next()
        .map(|el| jsoup_text(el).to_lowercase())
        .as_deref()
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        _ => 0,
    };

    let title = jsoup_text(heading);
    let rating_raw = stat_value(doc, "skor")?.and_then(|v| v.parse::<f64>().ok());
    let year = meta_value(doc, "Tahun Rilis")?;
    let views_raw = stat_value(doc, "dilihat")?;
    let serialization = meta_value(doc, "Serialisasi")?;
    let alt_titles = parse_alt_titles(doc, &alt_sel, &title);
    let original_language = series_type
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);
    let manga_stats = MangaStats {
        views: views_raw.as_deref().and_then(parse_count),
        ..MangaStats::default()
    };
    let rating = rating_raw.and_then(|value| rating_from_scale(value, 10.0, None));
    let extra_info = build_extra_info(year.as_deref(), serialization.as_deref());

    let views_text = views_raw.as_deref().map(|v| format!("{v} dilihat"));
    let mut md = MarkdownDescription::default();
    md.rating(rating_raw);
    md.info(&[
        series_type.as_deref(),
        year.as_deref(),
        views_text.as_deref(),
    ]);
    md.description_element(doc.select(&synopsis_sel).next(), base);
    md.field("Serialisasi", serialization.as_deref());
    md.alt_titles(&alt_titles, "Judul Alternatif");

    Ok(SManga {
        title: Some(title),
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .and_then(|img| image_url(base, img)),
        author: meta_value(doc, "Penulis")?,
        artist: meta_value(doc, "Artist")?,
        genre,
        original_language,
        status,
        description: md.build(),
        stats: manga_stats,
        rating,
        extra_info,
        alt_titles,
        ..SManga::default()
    })
}

fn parse_alt_titles(doc: &Html, alt_sel: &scraper::Selector, title: &str) -> Vec<String> {
    let title_trimmed = title.trim();
    let mut out = Vec::new();
    if let Some(el) = doc.select(alt_sel).next() {
        for part in jsoup_text(el).split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !out.iter().any(|existing: &String| existing == trimmed)
            {
                out.push(trimmed.to_owned());
            }
        }
    }
    out
}

fn build_extra_info(year: Option<&str>, serialization: Option<&str>) -> Vec<ExtraInfo> {
    let mut out = Vec::new();
    for (label, raw) in [("Tahun Rilis", year), ("Serialisasi", serialization)] {
        if let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) {
            out.push(ExtraInfo {
                label: label.to_owned(),
                value: val.to_owned(),
            });
        }
    }
    out
}

fn parse_count(text: &str) -> Option<i64> {
    static COUNT_RE: std::sync::LazyLock<Option<Regex>> =
        std::sync::LazyLock::new(|| Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").ok());
    let caps = COUNT_RE.as_ref()?.captures(text)?;
    let number = caps.get(1)?.as_str();
    let suffix = caps.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let parsed = number.replace(',', ".").parse::<f64>().ok()?;
    let scaled = (parsed * multiplier).round();
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "view count is a finite rounded f64"
    )]
    Some(scaled as i64)
}

fn meta_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    dl_value(doc, ".bm-meta div", label)
}

fn stat_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    dl_value(doc, ".bm-series__stats div", label)
}

fn dl_value(doc: &Html, div_css: &str, label: &str) -> Result<Option<String>, SourceError> {
    let div_sel = parse_selector(div_css)?;
    let needle = label.to_lowercase();
    for div in doc.select(&div_sel) {
        let has_dt = div.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "dt" && own_text(child).to_lowercase().contains(&needle)
        });
        if has_dt {
            let dd = div
                .children()
                .filter_map(ElementRef::wrap)
                .find(|child| child.value().name() == "dd");
            return Ok(dd.and_then(text_or_none));
        }
    }
    Ok(None)
}

pub(crate) fn parse_chapter_script(doc: &Html) -> Result<ChapterScript, SourceError> {
    let script_sel = parse_selector("script")?;
    let script = doc
        .select(&script_sel)
        .map(|el| el.text().collect::<String>())
        .find(|data| data.to_lowercase().contains("agcchapterlistconfig"))
        .ok_or_else(|| SourceError::Other("missing agcChapterListConfig script".to_owned()))?;

    let initial_json = INITIAL_CHAPTERS_RE
        .as_ref()
        .and_then(|re| re.captures(&script))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str())
        .ok_or_else(|| SourceError::Other("missing agcInitialChapters".to_owned()))?;
    let initial: Vec<ChapterDto> = serde_json::from_str(initial_json)
        .map_err(|error| SourceError::Other(format!("invalid initial chapters JSON: {error}")))?;

    let total = TOTAL_RE
        .as_ref()
        .and_then(|re| re.captures(&script))
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().parse::<usize>().ok())
        .ok_or_else(|| SourceError::Other("missing chapter total".to_owned()))?;

    let series_id = SERIES_ID_RE
        .as_ref()
        .and_then(|re| re.captures(&script))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned());

    Ok(ChapterScript {
        initial,
        total,
        series_id,
    })
}

pub(crate) fn build_chapters(
    chapters: Vec<ChapterDto>,
    dates: &HashMap<i64, Option<i64>>,
    now_ms: i64,
) -> Vec<SChapter> {
    chapters
        .into_iter()
        .map(|chapter| {
            let timestamp = chapter
                .date
                .or_else(|| dates.get(&chapter.id).copied().flatten());
            let date_upload = timestamp.map_or_else(
                || parse_relative_date(&chapter.time, now_ms),
                |secs| secs * 1000,
            );
            SChapter {
                url: strip_domain(&chapter.url),
                name: format!("Chapter {}", chapter.chapter),
                date_upload,
                ..SChapter::default()
            }
        })
        .collect()
}

pub(crate) fn parse_relative_date(time: &str, now_ms: i64) -> i64 {
    let lower = time.to_lowercase();
    let Some(caps) = RELATIVE_DATE_RE.as_ref().and_then(|re| re.captures(&lower)) else {
        return 0;
    };
    let Some(value) = caps.get(1).and_then(|m| m.as_str().parse::<i64>().ok()) else {
        return 0;
    };
    let Some(unit) = caps.get(2).map(|m| m.as_str()) else {
        return 0;
    };
    let Some(now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let date = if unit.starts_with("sec") || unit == "detik" {
        Some(now - Duration::seconds(value))
    } else if unit.starts_with("min") || unit == "menit" {
        Some(now - Duration::minutes(value))
    } else if unit.starts_with("hour") || unit == "jam" {
        Some(now - Duration::hours(value))
    } else if unit.starts_with("day") || unit == "hari" {
        Some(now - Duration::days(value))
    } else if unit.starts_with("week") || unit == "minggu" {
        Some(now - Duration::weeks(value))
    } else if unit.starts_with("month") || unit == "bulan" {
        u32::try_from(value)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m)))
    } else if unit.starts_with("year") || unit == "tahun" {
        u32::try_from(value)
            .ok()
            .and_then(|y| y.checked_mul(12))
            .and_then(|m| now.checked_sub_months(Months::new(m)))
    } else {
        None
    };
    date.map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector(".reader-area img")?;
    let mut seen = HashSet::new();
    let mut pages = Vec::new();
    for img in doc.select(&img_sel) {
        let url = image_url(base, img)
            .ok_or_else(|| SourceError::Other("missing reader image url".to_owned()))?;
        if seen.insert(url.clone()) {
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            });
        }
    }
    Ok(pages)
}

pub(crate) fn parse_genres(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let input_sel = parse_selector(r#"#bm-filter-panel input[name="genre[]"]"#)?;
    let mut genres = Vec::new();
    for input in doc.select(&input_sel) {
        let Some(value) = input.attr("value").filter(|v| !v.is_empty()) else {
            continue;
        };
        let parent = input
            .parent()
            .and_then(ElementRef::wrap)
            .ok_or_else(|| SourceError::Other("missing genre input parent".to_owned()))?;
        genres.push((jsoup_text(parent), value.to_owned()));
    }
    Ok(genres)
}

pub(crate) fn parse_reader_series_slug(
    doc: &Html,
    base: &Url,
) -> Result<Option<String>, SourceError> {
    let sel = parse_selector("a.agc-reader-cover")?;
    let Some(el) = doc.select(&sel).next() else {
        return Ok(None);
    };
    let href = abs_url(base, el, "href");
    let Ok(url) = Url::parse(&href) else {
        return Ok(None);
    };
    let slug = url
        .path_segments()
        .and_then(|mut segs| segs.nth(1))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(slug)
}

pub(crate) fn parse_portal_short_link(doc: &Html, base: &Url) -> Result<Option<Url>, SourceError> {
    let sel = parse_selector("a.btn.main")?;
    let Some(el) = doc.select(&sel).next() else {
        return Ok(None);
    };
    let href = abs_url(base, el, "href");
    let Ok(url) = Url::parse(&href) else {
        return Ok(None);
    };
    let Some(query) = url.query() else {
        return Ok(None);
    };
    Ok(Url::parse(query).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_date_parses_english_and_indonesian_units() {
        let now = 1_700_000_000_000;
        assert_eq!(
            parse_relative_date("4 days lalu", now),
            now - 4 * 86_400_000
        );
        assert_eq!(parse_relative_date("2 jam lalu", now), now - 2 * 3_600_000);
        assert_eq!(parse_relative_date("30 menit lalu", now), now - 30 * 60_000);
        assert_eq!(parse_relative_date("unknown", now), 0);
    }

    #[test]
    fn dl_value_matches_direct_dt_and_dd_only() {
        let html = Html::parse_document(
            r#"
            <dl class="bm-meta">
                <div><dt>Penulis</dt><dd>Son Jeho</dd></div>
                <div><dt>Tahun Rilis</dt><dd>2018</dd></div>
                <div><dt>Empty</dt><dd>   </dd></div>
            </dl>
            "#,
        );
        assert_eq!(
            meta_value(&html, "Penulis").unwrap().as_deref(),
            Some("Son Jeho")
        );
        assert_eq!(
            meta_value(&html, "Tahun Rilis").unwrap().as_deref(),
            Some("2018")
        );
        assert_eq!(meta_value(&html, "Empty").unwrap(), None);
        assert_eq!(meta_value(&html, "Missing").unwrap(), None);
    }

    #[test]
    fn parse_genres_skips_empty_values() {
        let html = Html::parse_document(
            r#"
            <div id="bm-filter-panel">
                <label><input type="checkbox" name="genre[]" value="">All</label>
                <label><input type="checkbox" name="genre[]" value="action">Action</label>
                <label><input type="checkbox" name="genre[]" value="romance">Romance</label>
            </div>
            "#,
        );
        assert_eq!(
            parse_genres(&html).unwrap(),
            vec![
                ("Action".to_owned(), "action".to_owned()),
                ("Romance".to_owned(), "romance".to_owned()),
            ]
        );
    }
}
