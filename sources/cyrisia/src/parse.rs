use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    ContentRating, ExternalLink, MangaStats, ReadingMode, SChapter, SManga, SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{comic_type_language, rating_from_scale};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use url::Url;

use crate::dto::{ChapterListDto, MetadataDto, to_title};

static COMIC_KIND_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".skind-comic"));
static COVER_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sh-cover"));
static SCRIPT_SEL: LazyLock<Selector> = LazyLock::new(|| sel("script"));
static RATE_VAL_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sh-rate-val b"));
static RATE_N_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sh-rate-val .sh-n"));
static EXT_LINK_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".ext-links a"));
static VIEWS_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sh-stat[title=\"views\"]"));
static CH_DATA_SEL: LazyLock<Selector> = LazyLock::new(|| sel("#ch-data"));
static REL_CARD_SEL: LazyLock<Selector> = LazyLock::new(|| sel("a.related-card"));

static VOLUME_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "compile-time constant regex")]
    Regex::new(r"^vol (\d+)").unwrap()
});

fn sel(css: &str) -> Selector {
    #[expect(clippy::unwrap_used, reason = "compile-time constant CSS selector")]
    Selector::parse(css).unwrap()
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs(base: &Url, raw: &str) -> Option<String> {
    base.join(raw).ok().map(String::from)
}

pub(crate) fn is_comic_page(html: &str) -> bool {
    let doc = Html::parse_document(html);
    doc.select(&COMIC_KIND_SEL).next().is_some()
}

pub(crate) fn parse_details(html: &str, base: &Url, name: &str, metadata: &MetadataDto) -> SManga {
    let doc = Html::parse_document(html);
    let thumbnail_url = doc
        .select(&COVER_SEL)
        .next()
        .and_then(|el| el.value().attr("src"))
        .and_then(|src| abs(base, src));
    let status = match metadata.status() {
        Some("ongoing") => 1,
        Some("complete" | "completed") => 2,
        _ => 0,
    };
    let original_language = metadata
        .genres
        .iter()
        .find_map(|g| comic_type_language(g))
        .map(str::to_owned);
    let is_mature = doc
        .select(&SCRIPT_SEL)
        .any(|el| el.inner_html().contains("CYRISIA_MATURE=true"));
    let content_rating = is_mature.then_some(ContentRating::Adults);
    let reading_mode = metadata.is_long_strip().then_some(ReadingMode::LongStrip);
    let votes = doc
        .select(&RATE_N_SEL)
        .next()
        .map(text)
        .and_then(|s| parse_count(&s));
    let rating = doc
        .select(&RATE_VAL_SEL)
        .next()
        .map(text)
        .and_then(|s| s.parse::<f64>().ok())
        .and_then(|score| {
            rating_from_scale(score, 10.0, votes.and_then(|v| i32::try_from(v).ok()))
        });
    let mut md = MarkdownDescription::default();
    if let Some(syn) = metadata.synopsis.as_deref() {
        md.description_text(syn);
    }
    let mut seen_genres = HashSet::new();
    let genres = metadata
        .genres
        .iter()
        .filter(|g| seen_genres.insert(g.to_lowercase()))
        .cloned()
        .collect();
    let external_links = doc
        .select(&EXT_LINK_SEL)
        .filter_map(|a| {
            let href = a.value().attr("href")?;
            Some(ExternalLink {
                label: text(a),
                url: abs(base, href)?,
                language: None,
            })
        })
        .collect();
    let views = doc
        .select(&VIEWS_SEL)
        .next()
        .map(text)
        .and_then(|s| parse_count(&s));
    SManga {
        url: name.to_owned(),
        title: Some(to_title(name)),
        alt_titles: metadata.alt_titles(),
        thumbnail_url,
        status,
        original_language,
        content_rating,
        reading_mode,
        rating,
        description: md.build(),
        genres,
        external_links,
        stats: MangaStats {
            views,
            ..Default::default()
        },
        initialized: true,
        ..Default::default()
    }
}

pub(crate) fn parse_chapters(html: &str, name: &str) -> Result<Vec<SChapter>, SourceError> {
    let doc = Html::parse_document(html);
    let Some(raw) = doc.select(&CH_DATA_SEL).next().map(|el| el.inner_html()) else {
        return Ok(Vec::new());
    };
    let list: ChapterListDto =
        serde_json::from_str(&raw).map_err(|err| SourceError::Other(err.to_string()))?;
    let mut chapters: Vec<SChapter> = list
        .rows
        .into_iter()
        .filter_map(|row| {
            let mut it = row.into_iter();
            let file = it.next()?;
            let label = it.next()?;
            let date = it.next()?;
            let volume = VOLUME_REGEX
                .captures(&label)
                .and_then(|caps| caps.get(1))
                .map(|m| m.as_str().to_owned());
            let mut memo = Map::new();
            memo.insert("series".to_owned(), Value::String(name.to_owned()));
            Some(SChapter {
                url: file,
                name: label,
                volume,
                date_upload: parse_date(&date),
                number: Some("nan".to_owned()),
                memo,
                ..Default::default()
            })
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn parse_related_names(html: &str, base: &Url) -> Vec<String> {
    let doc = Html::parse_document(html);
    doc.select(&REL_CARD_SEL)
        .filter_map(|link| {
            let href = link.value().attr("href")?;
            let url = base.join(href).ok()?;
            url.path_segments()?.nth(1).map(percent_decode_segment)
        })
        .collect()
}

pub(crate) fn percent_decode_segment(seg: &str) -> String {
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%'
            && let (Some(&b1), Some(&b2)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(hi), Some(lo)) = (hex_val(b1), hex_val(b2))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(b);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| seg.to_owned())
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_date(raw: &str) -> i64 {
    NaiveDate::parse_from_str(raw.trim(), "%b %d, %Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|dt| Local.from_local_datetime(&dt).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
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
