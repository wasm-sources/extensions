use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};
use ext_common::{
    Response,
    api::{
        MangaUpdate, MangasPage, SChapter, SManga, STATUS_COMPLETED, STATUS_ON_HIATUS,
        STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
    },
    metadata::{chapter_number_string, comic_type_language},
};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use url::{Position, Url};

use super::{decode, parse_url};

fn css(value: &str) -> Result<Selector, SourceError> {
    Selector::parse(value).map_err(|e| SourceError::Other(e.to_string()))
}

fn text(node: ElementRef<'_>) -> String {
    node.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn required<'a>(node: ElementRef<'a>, selector: &str) -> Result<ElementRef<'a>, SourceError> {
    node.select(&css(selector)?)
        .next()
        .ok_or_else(|| SourceError::Other(format!("Missing {selector}")))
}

fn absolute(base: &Url, node: ElementRef<'_>, attr: &str) -> String {
    node.attr(attr)
        .and_then(|s| base.join(s).ok())
        .map_or_else(String::new, Into::into)
}

fn path(base: &Url, node: ElementRef<'_>) -> Result<String, SourceError> {
    let link = parse_url(&absolute(base, node, "href"))?;
    Ok(decode(&link[Position::BeforePath..]))
}

pub(crate) fn catalogue(response: &Response, page: i32) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(&response.text());
    let base = parse_url(&response.url)?;
    let mut mangas = Vec::new();
    let img = css("img")?;
    for card in doc.select(&css("a[data-card-slug]")?) {
        mangas.push(SManga {
            url: path(&base, card)?,
            title: Some(text(required(card, "h3")?)),
            thumbnail_url: card.select(&img).next().map(|n| absolute(&base, n, "src")),
            ..SManga::default()
        });
    }
    let next = css(&format!("a[href*='page={}']", page.saturating_add(1)))?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

#[derive(Deserialize)]
struct Graph {
    #[serde(rename = "@graph")]
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "@id")]
    id: Option<String>,
    description: Option<String>,
    genre: Option<Value>,
}

fn details(doc: &Html, base: &Url, url: String) -> Result<SManga, SourceError> {
    let mut info = HashMap::new();
    for dt in doc.select(&css("dt")?) {
        if let Some(value) = dt.next_siblings().find_map(ElementRef::wrap) {
            info.insert(text(dt), text(value));
        }
    }
    let mut genres = Vec::new();
    let kind = info.remove("Type").map(|kind| {
        kind.split_once(' ')
            .map_or(kind.as_str(), |(_, s)| s)
            .to_owned()
    });
    if let Some(kind) = &kind {
        genres.push(kind.clone());
    }
    let mut description = None;
    if let Some(script) = doc
        .select(&css("script[type='application/ld+json']")?)
        .next()
    {
        let graph: Graph = serde_json::from_str(&script.inner_html())
            .map_err(|e| SourceError::Other(e.to_string()))?;
        if let Some(series) = graph
            .nodes
            .into_iter()
            .find(|n| n.id.as_deref().is_some_and(|id| id.ends_with("#book")))
        {
            description = series.description;
            match series.genre {
                Some(Value::String(s)) => genres.push(s),
                Some(Value::Array(values)) => {
                    genres.extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
                }
                _ => {}
            }
        }
    }
    Ok(SManga {
        url,
        title: Some(text(required(doc.root_element(), "h1")?)),
        thumbnail_url: doc
            .select(&css("meta[property='og:image']")?)
            .next()
            .map(|n| absolute(base, n, "content")),
        author: info.remove("Auteur"),
        artist: info.remove("Artiste"),
        description,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status: match info.get("Statut").map(String::as_str) {
            Some("En Cours") => STATUS_ONGOING,
            Some("Terminé") => STATUS_COMPLETED,
            Some("En Pause") => STATUS_ON_HIATUS,
            Some("Abandonné") => 7,
            _ => STATUS_UNKNOWN,
        },
        initialized: true,
        original_language: kind
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned),
        ..SManga::default()
    })
}

fn paris_midnight(meta: &str) -> Option<i64> {
    let mut parts = meta.split('·').next()?.split_whitespace();
    let day = parts.next()?.parse().ok()?;
    let month = match parts.next()?.to_lowercase().as_str() {
        "janvier" => 1,
        "février" => 2,
        "mars" => 3,
        "avril" => 4,
        "mai" => 5,
        "juin" => 6,
        "juillet" => 7,
        "août" => 8,
        "septembre" => 9,
        "octobre" => 10,
        "novembre" => 11,
        "décembre" => 12,
        _ => return None,
    };
    let year = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let last_sunday = |m| {
        NaiveDate::from_ymd_opt(year, m, 31).map(|end| 31 - end.weekday().num_days_from_sunday())
    };
    let summer = match month {
        3 => day > last_sunday(3)?,
        4..=9 => true,
        10 => day <= last_sunday(10)?,
        _ => false,
    };
    Some(
        date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis()
            - if summer { 7_200_000 } else { 3_600_000 },
    )
}

pub(crate) fn update(response: &Response, url: String) -> Result<MangaUpdate, SourceError> {
    let doc = Html::parse_document(&response.text());
    let base = parse_url(&response.url)?;
    let manga = details(&doc, &base, url)?;
    let mut chapters = Vec::new();
    let number = css("[data-ch-num]")?;
    for link in doc.select(&css("a[data-chapter-slug]")?) {
        let mut url = path(&base, link)?;
        if let Some(index) = url.rfind('/') {
            url.truncate(index);
        }
        let label = link
            .select(&number)
            .next()
            .ok_or_else(|| SourceError::Other("Missing chapter label".into()))?;
        let name = text(label);
        let date_upload = label
            .parent()
            .and_then(|p| p.next_siblings().find_map(ElementRef::wrap))
            .and_then(|n| paris_midnight(&text(n)))
            .unwrap_or_default();
        let (chapter_number, chapter_num_str) = if name.starts_with("Chapitre") {
            let parsed = link
                .attr("data-chapter-slug")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(f64::NAN);
            let f32_num = link
                .attr("data-chapter-slug")
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(-1.0);
            (f32_num, Some(chapter_number_string(parsed)))
        } else {
            (-1.0, None)
        };
        chapters.push(SChapter {
            url,
            name,
            date_upload,
            chapter_number,
            number: chapter_num_str,
            ..SChapter::default()
        });
    }
    Ok(MangaUpdate {
        manga,
        chapters,
        related: None,
    })
}

pub(crate) fn by_url(response: &Response, url: String) -> Result<Option<SManga>, SourceError> {
    let doc = Html::parse_document(&response.text());
    if doc.select(&css("a[data-chapter-slug]")?).next().is_none() {
        return Ok(None);
    }
    details(&doc, &parse_url(&response.url)?, url).map(Some)
}

pub(crate) enum Reader {
    Challenge(String),
    Image(String, Option<String>),
}

pub(crate) fn reader(response: &Response) -> Result<Reader, SourceError> {
    let doc = Html::parse_document(&response.text());
    if let Some(node) = doc.select(&css(".cf-turnstile")?).next() {
        return Ok(Reader::Challenge(
            node.attr("data-sitekey").unwrap_or_default().into(),
        ));
    }
    let image = doc
        .select(&css("img[data-page-img]")?)
        .next()
        .ok_or_else(|| SourceError::Other("Image de la page introuvable".into()))?;
    let history = doc
        .select(&css("script#reader-history")?)
        .next()
        .map(|n| n.inner_html());
    Ok(Reader::Image(
        absolute(&parse_url(&response.url)?, image, "src"),
        history,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paris_dates() {
        assert_eq!(
            paris_midnight("11 mai 2025 · 161 p."),
            Some(1_746_914_400_000)
        );
        assert_eq!(paris_midnight("15 JANVIER 2024"), Some(1_705_273_200_000));
        for (start, end, hours) in [
            ("30 mars 2025", "31 mars 2025", 23),
            ("26 octobre 2025", "27 octobre 2025", 25),
        ] {
            assert_eq!(
                paris_midnight(end).unwrap() - paris_midnight(start).unwrap(),
                hours * 3_600_000
            );
        }
        assert_eq!(paris_midnight("inconnu"), None);
    }
}
