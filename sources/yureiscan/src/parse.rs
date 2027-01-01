use std::collections::HashMap;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Europe::Paris;
use ext_common::api::{
    ContentRating, ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, SourceError,
    UpdateStrategy,
};
use ext_common::metadata::{comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::description::Description;
use crate::html::{abs_url, jsoup_text, own_text, select_all, select_first, url_without_domain};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_DROPPED: i32 = 7;
const UNKNOWN_NAME: &str = "Inconnu";
const DATE_FORMAT: &str = "%d/%m/%Y";

#[derive(Deserialize)]
pub(crate) struct SearchResultDto {
    id: i32,
    title: String,
    #[serde(rename = "cover_image", default)]
    cover_image: Option<String>,
}

impl SearchResultDto {
    pub(crate) fn into_manga(self) -> SManga {
        SManga {
            title: Some(self.title),
            thumbnail_url: self.cover_image,
            ..blank_manga(format!("/manga.php?id={}", self.id))
        }
    }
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

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

pub(crate) fn parse_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for card in select_all(doc.root_element(), "a.manga-card")? {
        let title = select_first(card, "h2")?.ok_or_else(|| missing("series title"))?;
        mangas.push(SManga {
            title: Some(jsoup_text(title)),
            thumbnail_url: image_of(base, card)?,
            ..blank_manga(format!(
                "/manga.php?id={}",
                series_id(&abs_url(base, card, "href"))?
            ))
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn image_of(base: &Url, scope: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    Ok(select_first(scope, "img")?.map(|img| abs_url(base, img, "src")))
}

pub(crate) fn parse_latest(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas: Vec<SManga> = Vec::new();
    for release in select_all(doc.root_element(), "a.sortie-item")? {
        let url = format!(
            "/manga.php?id={}",
            series_id(&abs_url(base, release, "href"))?
        );
        let title =
            select_first(release, ".sortie-title")?.ok_or_else(|| missing("release title"))?;
        let manga = SManga {
            title: Some(jsoup_text(title)),
            thumbnail_url: image_of(base, release)?,
            ..blank_manga(url)
        };
        if !mangas.iter().any(|known| known.url == manga.url) {
            mangas.push(manga);
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn series_id(href: &str) -> Result<String, SourceError> {
    Url::parse(href)
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "id")
                .map(|(_, value)| value.into_owned())
        })
        .ok_or_else(|| missing("series id"))
}

pub(crate) fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let title = select_first(root, "h1.manga-title")?.ok_or_else(|| missing("series title"))?;
    let info = info_labels(root)?;
    let status = status_code(info.get("Statut").map(String::as_str));
    let genres = select_all(root, ".genres-list .genre-tag")?
        .into_iter()
        .map(jsoup_text)
        .collect::<Vec<_>>();
    let update_strategy = if status == STATUS_COMPLETED {
        UpdateStrategy::OnlyFetchOnce
    } else {
        UpdateStrategy::AlwaysUpdate
    };
    let average = select_first(root, ".rating-avg-number")?
        .map(jsoup_text)
        .and_then(|text| text.parse::<f64>().ok());
    let votes = select_first(root, ".rating-avg-count")?
        .map(jsoup_text)
        .and_then(|text| text.split(' ').next().and_then(|count| count.parse().ok()));
    let rating = average.and_then(|avg| rating_from_scale(avg, 5.0, votes));
    let original_language = info
        .get("Type")
        .map(|kind| kind.split(" (").next().unwrap_or(kind))
        .and_then(comic_type_language)
        .map(str::to_owned);
    let content_rating = genres
        .iter()
        .any(|genre| genre == "Adulte")
        .then_some(ContentRating::Adults);
    let extra_info = info.get("Commencé le").map_or_default(|value| {
        vec![ExtraInfo {
            label: "Commencé le".to_owned(),
            value: value.clone(),
        }]
    });
    let views =
        select_first(root, ".views-badge")?.and_then(|badge| parse_count(&jsoup_text(badge)));
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url: select_first(root, "img.manga-cover")?.map(|img| abs_url(base, img, "src")),
        author: info
            .get("Auteur")
            .filter(|v| v.as_str() != UNKNOWN_NAME)
            .cloned(),
        artist: info
            .get("Artiste")
            .filter(|v| v.as_str() != UNKNOWN_NAME)
            .cloned(),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        original_language,
        content_rating,
        rating,
        extra_info,
        stats: MangaStats {
            views,
            ..MangaStats::default()
        },
        update_strategy,
        description: description(root, base, &info)?,
        ..blank_manga(url.to_owned())
    })
}

fn info_labels(root: ElementRef<'_>) -> Result<HashMap<String, String>, SourceError> {
    let mut labels = HashMap::new();
    for item in select_all(root, ".manga-info-list li")? {
        let strong = select_first(item, "strong")?.ok_or_else(|| missing("info label"))?;
        let label = jsoup_text(strong);
        let label = label.strip_suffix(" :").unwrap_or(&label).to_owned();
        labels.insert(label, own_text(item));
    }
    Ok(labels)
}

fn status_code(label: Option<&str>) -> i32 {
    match label.map(str::to_lowercase).as_deref() {
        Some("en cours") => STATUS_ONGOING,
        Some("terminé") => STATUS_COMPLETED,
        Some("abandonné") => STATUS_DROPPED,
        Some("en pause") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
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

fn description(
    root: ElementRef<'_>,
    base: &Url,
    info: &HashMap<String, String>,
) -> Result<Option<String>, SourceError> {
    let mut description = Description::default();
    description.info(&[info.get("Type").map(String::as_str)]);
    if let Some(synopsis) = select_first(root, ".synopsis-section p")? {
        description.description_html(&synopsis.inner_html(), base.as_str());
    }
    Ok(description.build())
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for card in select_all(doc.root_element(), "a.chapter-card")? {
        let name =
            select_first(card, ".chapter-number")?.ok_or_else(|| missing("chapter number"))?;
        let date_upload =
            select_first(card, ".chapter-date")?.map_or(0, |date| parse_date(&jsoup_text(date)));
        chapters.push(SChapter {
            url: url_without_domain(&abs_url(base, card, "href")),
            name: jsoup_text(name),
            date_upload,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, DATE_FORMAT) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Paris
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |local| local.timestamp_millis())
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = select_all(doc.root_element(), "#pagesContainer img.page-image")?;
    Ok(images
        .into_iter()
        .enumerate()
        .map(|(index, img)| {
            let lazy = abs_url(base, img, "data-src");
            let image_url = if lazy.is_empty() {
                abs_url(base, img, "src")
            } else {
                lazy
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_use_paris_midnight() {
        assert_eq!(parse_date("01/07/2024"), 1_719_784_800_000);
        assert_eq!(parse_date("15/01/2024"), 1_705_273_200_000);
        assert_eq!(parse_date("2024-01-15"), 0);
    }

    #[test]
    fn series_ids_come_from_the_query() -> Result<(), SourceError> {
        assert_eq!(series_id("https://yurei-scan.fr/manga.php?id=42")?, "42");
        assert!(series_id("https://yurei-scan.fr/manga.php").is_err());
        Ok(())
    }
}
