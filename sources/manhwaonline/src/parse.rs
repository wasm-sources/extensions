use chrono::{FixedOffset, NaiveDate, TimeZone, Utc};
use ext_common::api::{
    ContentRating, ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, SourceError,
    UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html};
use serde_json::{Map, Value};
use url::Url;

use crate::html::{abs_url, jsoup_text, own_text, select_all, select_first, texts};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const MANGA_PATH: &str = "mangaPath";
const DATE_FORMAT: &str = "%d.%m.%y";
const RECORDING_HOST_OFFSET_SECONDS: i32 = 7 * 60 * 60;

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

pub(crate) fn blank_manga(url: String) -> SManga {
    SManga {
        url,
        title: None,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let mut mangas = Vec::new();
    for card in select_all(root, "article.chapter-card")? {
        mangas.push(parse_card(card, base)?);
    }
    let has_next_page = select_first(root, "a[rel=next]")?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = select_first(card, "a.title")?.ok_or_else(|| missing("card title link"))?;
    let url = link_path(base, link)?;
    let thumbnail_url = select_first(card, "a.cover img")?.map(|img| abs_url(base, img, "src"));
    Ok(SManga {
        title: Some(jsoup_text(link)),
        thumbnail_url,
        ..blank_manga(url)
    })
}

fn link_path(base: &Url, link: ElementRef<'_>) -> Result<String, SourceError> {
    let absolute = abs_url(base, link, "href");
    Url::parse(&absolute)
        .map(|url| url.path().to_owned())
        .map_err(|error| SourceError::Other(format!("url {absolute}: {error}")))
}

pub(crate) fn parse_details(manga: SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let title_el = select_first(root, "h1.comic-title")?
        .or(select_first(root, "div.post-title h1")?)
        .ok_or_else(|| missing("title"))?;
    let title = jsoup_text(title_el);
    let thumbnail_url = select_first(root, "img.manga-cover")?
        .or(select_first(root, "div.summary_image img")?)
        .map(|img| abs_url(base, img, "src"));
    let author = join_or_none(&texts(
        root,
        ".hero-by a[href*=\"/manga-author/\"], .author-content a",
    )?);
    let artist = join_or_none(&texts(
        root,
        ".hero-by a[href*=\"/manga-artist/\"], .artist-content a",
    )?);
    let genres = distinct_genres(root)?;
    let status = status_code(select_first(root, ".hero-status")?.map(own_text).as_deref());
    let alt_raw = select_first(root, ".manga-alt")?.map_or_else(String::new, jsoup_text);
    let alt_titles: Vec<String> = alt_raw
        .split([',', '\n'])
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.to_lowercase() != title.to_lowercase())
        .map(str::to_owned)
        .collect();
    let original_language = texts(root, "span[title=\"Tipo\"]")?
        .into_iter()
        .find_map(|kind| comic_type_language(&kind).map(str::to_owned));
    let content_rating = genres
        .iter()
        .any(|genre| genre == "+18")
        .then_some(ContentRating::Adults);
    let avg = select_first(root, "#averagerate")?
        .map(jsoup_text)
        .and_then(|v| v.parse::<f64>().ok());
    let votes = select_first(root, "#countrate")?
        .map(jsoup_text)
        .and_then(|v| v.parse::<i32>().ok());
    let rating = avg.and_then(|v| rating_from_scale(v, 5.0, votes));
    let followers = select_first(root, ".add-bookmark .action_detail")?
        .and_then(|el| parse_count(&jsoup_text(el)));
    let extra_info = select_first(root, "a[href*=\"/manga-release/\"]")?
        .map(jsoup_text)
        .filter(|value| !value.is_empty())
        .map_or_default(|value| {
            vec![ExtraInfo {
                label: "Año de lanzamiento".to_owned(),
                value,
            }]
        });
    let description = parse_description(root, base)?;
    Ok(SManga {
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author,
        artist,
        genre: join_or_none(&genres),
        original_language,
        content_rating,
        rating,
        stats: MangaStats {
            followers,
            ..MangaStats::default()
        },
        extra_info,
        status,
        description,
        ..manga
    })
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned: String = text
        .chars()
        .filter(|c| {
            c.is_ascii_digit() || matches!(c, '.' | ',' | 'k' | 'K' | 'm' | 'M' | 'b' | 'B')
        })
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let last = cleaned.chars().last()?;
    let (num_part, multiplier) = match last {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let normalized = if multiplier > 1.0 {
        num_part.replace(',', ".")
    } else {
        num_part.replace([',', '.'], "")
    };
    let value = normalized.parse::<f64>().ok()?;
    let scaled = (value * multiplier).round();
    if !scaled.is_finite() || scaled < 0.0 {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled is finite and non-negative"
    )]
    Some(scaled as i64)
}

fn join_or_none(values: &[String]) -> Option<String> {
    (!values.is_empty()).then(|| values.join(", "))
}

fn distinct_genres(root: ElementRef<'_>) -> Result<Vec<String>, SourceError> {
    let candidates = texts(root, "span[title=\"Tipo\"]")?
        .into_iter()
        .chain(texts(root, ".manga-genres a")?);
    let mut genres: Vec<String> = Vec::new();
    for genre in candidates {
        let lowered = genre.to_lowercase();
        if !genres.iter().any(|known| known.to_lowercase() == lowered) {
            genres.push(genre);
        }
    }
    Ok(genres)
}

fn status_code(raw: Option<&str>) -> i32 {
    let label = raw
        .unwrap_or_default()
        .split('·')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    match label.as_str() {
        "en emisión" => STATUS_ONGOING,
        "completo" => STATUS_COMPLETED,
        "en pausa" => STATUS_ON_HIATUS,
        "cancelado" => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_description(root: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let mut description = MarkdownDescription::default();
    if let Some(body) = select_first(root, ".synopsis-body")? {
        description.description_html(&body.inner_html(), base.as_str(), false);
    }
    Ok(description.build())
}

pub(crate) fn parse_chapters(doc: &Html, location: &Url) -> Result<Vec<SChapter>, SourceError> {
    let manga_path = location.path().to_owned();
    let mut chapters = Vec::new();
    for row in select_all(doc.root_element(), ".chapter-list-full .chapter-row-full")? {
        let name = select_first(row, ".chapter-num")?.ok_or_else(|| missing("chapter name"))?;
        let date_upload =
            select_first(row, ".chapter-date")?.map_or(0, |date| parse_date(&jsoup_text(date)));
        let mut memo = Map::new();
        memo.insert(MANGA_PATH.to_owned(), Value::String(manga_path.clone()));
        chapters.push(SChapter {
            url: row
                .value()
                .attr("data-chapter-slug")
                .unwrap_or_default()
                .to_owned(),
            name: jsoup_text(name),
            date_upload,
            chapter_number: -1.0,
            scanlator: None,
            memo,
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, DATE_FORMAT) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(RECORDING_HOST_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |local| local.with_timezone(&Utc).timestamp_millis())
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = select_all(doc.root_element(), ".reader-pages img.reader-page")?;
    Ok(images
        .into_iter()
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_start_at_midnight_in_the_recording_zone() {
        assert_eq!(parse_date("02.12.26"), 1_796_144_400_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn status_labels_map_to_suwayomi_codes() {
        assert_eq!(status_code(Some(" Completo · 2024 ")), STATUS_COMPLETED);
        assert_eq!(status_code(Some("En emisión")), STATUS_ONGOING);
        assert_eq!(status_code(None), STATUS_UNKNOWN);
    }
}
