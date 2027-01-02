use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{Duration, Local, Months, TimeZone};
use ext_common::api::{
    ChapterStats, ChapterThumbnail, MangaStats, MangasPage, Page, ReadingMode, SChapter, SManga,
    SourceError,
};
use ext_common::markdown::html_to_markdown;
use ext_common::metadata::{chapter_number_string, comic_type_language};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Map, Value};
use url::Url;

use crate::dto::{GenreOption, LinkedDataDto};

static SERIES_CARD_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".card-series"));
static CARD_TITLE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".card-title"));
static REL_CARD_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".rel-card"));
static REL_TITLE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".rel-title"));
static NOVEL_BADGE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".type-badge--novel"));
static IMG_SEL: LazyLock<Selector> = LazyLock::new(|| sel("img"));
static NEXT_SEL: LazyLock<Selector> =
    LazyLock::new(|| sel("a.search-page-btn[aria-label=\"Next page\"]"));
static HERO_TYPE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-type"));
static HERO_TITLE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-title"));
static HERO_COVER_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-cover img"));
static HERO_AUTHOR_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-author > span"));
static LD_JSON_SEL: LazyLock<Selector> =
    LazyLock::new(|| sel("script[type=\"application/ld+json\"]"));
static HERO_STATUS_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-status"));
static SYNOPSIS_SEL: LazyLock<Selector> = LazyLock::new(|| sel("#synopsis"));
static HERO_GENRE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-genre"));
static HERO_STAT_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-stat"));
static HERO_STAT_LABEL_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-stat-label"));
static HERO_STAT_NUM_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".shero-stat-num"));
static CH_ROW_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sch-row"));
static CH_META_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sch-meta"));
static CH_TITLE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sch-title"));
static CH_TIMG_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".sch-timg"));
static READER_IMG_SEL: LazyLock<Selector> = LazyLock::new(|| sel(".reader-page > img"));
static GENRE_ITEM_SEL: LazyLock<Selector> =
    LazyLock::new(|| sel(".genre-dd-item[href^=\"/genre/\"]"));

static AGO_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "compile-time constant regex")]
    Regex::new(r"(\d+)(mo|[mhdwy]) ago").unwrap()
});

static VIEWS_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "compile-time constant regex")]
    Regex::new(r"\S+ views").unwrap()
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

fn own_text(el: ElementRef<'_>) -> String {
    el.children()
        .filter_map(|child| match child.value() {
            Node::Text(t) => Some(&*t.text),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs(base: &Url, raw: &str) -> Option<String> {
    base.join(raw).ok().map(String::from)
}

fn cover_url(img: ElementRef<'_>, base: &Url) -> Option<String> {
    let src = img.value().attr("src")?;
    let full = abs(base, src)?;
    Some(full.split('?').next().unwrap_or(&full).to_owned())
}

fn tidy_names(raw: &str) -> String {
    raw.replace(" ,", ",")
}

fn parse_mangas(
    doc: &Html,
    base: &Url,
    card_sel: &Selector,
    title_sel: &Selector,
) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    for card in doc.select(card_sel) {
        if card.select(&NOVEL_BADGE_SEL).next().is_some() {
            continue;
        }
        let href = card.value().attr("href").unwrap_or_default();
        let slug = base
            .join(href)
            .ok()
            .and_then(|u| u.path_segments()?.nth(1).map(str::to_owned))
            .ok_or_else(|| SourceError::Other("missing card slug".to_owned()))?;
        let title = card
            .select(title_sel)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        let thumbnail_url = card
            .select(&IMG_SEL)
            .next()
            .and_then(|img| cover_url(img, base));
        mangas.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url,
            ..Default::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn parse_listing(html: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(html);
    let mangas = parse_mangas(&doc, base, &SERIES_CARD_SEL, &CARD_TITLE_SEL)?;
    let has_next_page = doc.select(&NEXT_SEL).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_related(html: &str, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_document(html);
    parse_mangas(&doc, base, &REL_CARD_SEL, &REL_TITLE_SEL)
}

pub(crate) fn parse_details(html: &str, base: &Url, slug: &str) -> Result<SManga, SourceError> {
    let doc = Html::parse_document(html);
    let series_type = doc.select(&HERO_TYPE_SEL).next().map(text);
    let title = doc
        .select(&HERO_TITLE_SEL)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url = doc
        .select(&HERO_COVER_SEL)
        .next()
        .and_then(|img| cover_url(img, base));
    let author = doc
        .select(&HERO_AUTHOR_SEL)
        .next()
        .map(|el| tidy_names(&text(el)));
    let artist = doc
        .select(&LD_JSON_SEL)
        .next()
        .and_then(|el| serde_json::from_str::<LinkedDataDto>(&el.inner_html()).ok())
        .and_then(|ld| ld.artist().map(tidy_names));
    let status = match doc.select(&HERO_STATUS_SEL).next().map(text).as_deref() {
        Some("Ongoing") => 1,
        Some("Completed") => 2,
        Some("Hiatus") => 6,
        Some("Dropped") => 7,
        _ => 0,
    };
    let description = doc
        .select(&SYNOPSIS_SEL)
        .next()
        .map(|el| html_to_markdown(&el.inner_html(), base.as_str(), true))
        .filter(|md| !md.trim().is_empty());
    let mut seen = HashSet::new();
    let mut genres = Vec::new();
    if let Some(t) = series_type.clone()
        && seen.insert(t.clone())
    {
        genres.push(t);
    }
    for el in doc.select(&HERO_GENRE_SEL) {
        let g = text(el);
        if seen.insert(g.clone()) {
            genres.push(g);
        }
    }
    let original_language = series_type
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);
    let reading_mode = (series_type.as_deref() != Some("Manga")).then_some(ReadingMode::LongStrip);
    Ok(SManga {
        url: slug.to_owned(),
        title: Some(title),
        thumbnail_url,
        author,
        artist,
        status,
        description,
        genres,
        original_language,
        stats: MangaStats {
            views: parse_stat(&doc, "Views"),
            likes: parse_stat(&doc, "Likes"),
            ..Default::default()
        },
        reading_mode,
        initialized: true,
        ..Default::default()
    })
}

fn parse_stat(doc: &Html, label: &str) -> Option<i64> {
    doc.select(&HERO_STAT_SEL)
        .find(|stat| {
            stat.select(&HERO_STAT_LABEL_SEL)
                .any(|el| own_text(el).contains(label))
        })
        .and_then(|stat| stat.select(&HERO_STAT_NUM_SEL).next())
        .map(text)
        .and_then(|s| parse_count(&s))
        .filter(|&v| v > 0)
}

pub(crate) fn parse_chapters(
    html: &str,
    base: &Url,
    slug: &str,
    known_dates: &HashMap<String, i64>,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let doc = Html::parse_document(html);
    let mut chapters = Vec::new();
    for row in doc.select(&CH_ROW_SEL) {
        let href = row.value().attr("href").unwrap_or_default();
        let number_str = base
            .join(href)
            .ok()
            .and_then(|u| u.path_segments()?.nth(2).map(str::to_owned))
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let facts = row
            .select(&CH_META_SEL)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("missing chapter meta".to_owned()))?;
        let name = row
            .select(&CH_TITLE_SEL)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let num_f64 = number_str
            .parse::<f64>()
            .map_err(|err| SourceError::Other(err.to_string()))?;
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter chapter_number is f32 in the protocol"
        )]
        let chapter_number = num_f64 as f32;
        let date_upload = known_dates
            .get(&number_str)
            .copied()
            .unwrap_or_else(|| parse_date(&facts, now_ms));
        let thumbnail = row
            .select(&CH_TIMG_SEL)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs(base, src))
            .map(|url| ChapterThumbnail {
                url: url.replace("w=96", "w=200"),
                aspect_ratio: 1.0,
            });
        let views = VIEWS_REGEX
            .find(&facts)
            .and_then(|m| parse_count(m.as_str()));
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
        chapters.push(SChapter {
            url: number_str,
            name,
            chapter_number,
            number: Some(chapter_number_string(num_f64)),
            date_upload,
            thumbnail,
            stats: ChapterStats {
                views,
                ..Default::default()
            },
            memo,
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_date(facts: &str, now_ms: i64) -> i64 {
    let Some(caps) = AGO_REGEX.captures(facts) else {
        return 0;
    };
    let Some(count) = caps.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) else {
        return 0;
    };
    let Some(unit) = caps.get(2).map(|m| m.as_str()) else {
        return 0;
    };
    let Some(now) = Local.timestamp_millis_opt(now_ms).earliest() else {
        return 0;
    };
    let dt = match unit {
        "m" => Some(now - Duration::minutes(i64::from(count))),
        "h" => Some(now - Duration::hours(i64::from(count))),
        "d" => Some(now - Duration::days(i64::from(count))),
        "w" => Some(now - Duration::weeks(i64::from(count))),
        "mo" => now.checked_sub_months(Months::new(count)),
        _ => now.checked_sub_months(Months::new(count.saturating_mul(12))),
    };
    dt.map_or(0, |d| d.timestamp_millis())
}

pub(crate) fn parse_pages(html: &str, base: &Url) -> Vec<Page> {
    let doc = Html::parse_document(html);
    doc.select(&READER_IMG_SEL)
        .enumerate()
        .map(|(index, img)| {
            let image_url = img
                .value()
                .attr("data-src")
                .and_then(|src| abs(base, src))
                .unwrap_or_default();
            Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect()
}

pub(crate) fn parse_genres(html: &str, base: &Url) -> Vec<GenreOption> {
    let doc = Html::parse_document(html);
    doc.select(&GENRE_ITEM_SEL)
        .filter_map(|el| {
            let href = el.value().attr("href")?;
            if href.ends_with("/novel") {
                return None;
            }
            let slug = base.join(href).ok()?.path_segments()?.nth(1)?.to_owned();
            Some(GenreOption {
                name: text(el),
                slug,
            })
        })
        .collect()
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
