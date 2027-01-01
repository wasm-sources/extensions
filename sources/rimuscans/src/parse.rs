use ext_common::api::{SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};

use crate::dto::{ComicSeriesLd, NextChapterDto};
use crate::flight::Flight;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

pub(crate) fn parse_manga_details(doc: &Html, base_url: &str) -> Result<SManga, SourceError> {
    let ld = comic_series(doc)?;
    let badges = badges(doc);
    Ok(ld.to_smanga(
        base_url,
        badges.first().map(String::as_str),
        badges.get(1).map(String::as_str),
    ))
}

fn comic_series(doc: &Html) -> Result<ComicSeriesLd, SourceError> {
    let sel = selector(r#"script[type="application/ld+json"]"#)?;
    for script in doc.select(&sel) {
        let data: String = script.text().collect();
        if !data.contains("\"ComicSeries\"") {
            continue;
        }
        return serde_json::from_str(&data)
            .map_err(|error| SourceError::Other(format!("json-ld: {error}")));
    }
    Err(SourceError::Other("Détails introuvables".to_owned()))
}

fn badges(doc: &Html) -> Vec<String> {
    let Ok(h1_sel) = selector("h1") else {
        return Vec::new();
    };
    let Ok(span_sel) = selector("span") else {
        return Vec::new();
    };
    let Some(heading) = doc.select(&h1_sel).next() else {
        return Vec::new();
    };
    let previous = heading.prev_siblings().find_map(ElementRef::wrap);
    previous.map_or_else(Vec::new, |sibling| {
        sibling
            .select(&span_sel)
            .map(jsoup_text)
            .map(|text| text.trim().to_owned())
            .collect()
    })
}

pub(crate) fn parse_chapters(doc: &Html, slug: &str, show_premium: bool) -> Vec<SChapter> {
    let flight = Flight::from_document(doc);
    chapters_from_maps(flight.find_objects(&["number", "type"]), show_premium, slug)
}

fn chapters_from_maps(
    objects: Vec<Map<String, Value>>,
    show_premium: bool,
    slug: &str,
) -> Vec<SChapter> {
    let mut unique: Vec<NextChapterDto> = Vec::new();
    for object in objects {
        let Ok(chapter) = serde_json::from_value::<NextChapterDto>(Value::Object(object)) else {
            continue;
        };
        if unique
            .iter()
            .any(|known| known.number.to_bits() == chapter.number.to_bits())
        {
            continue;
        }
        unique.push(chapter);
    }
    unique.retain(|chapter| show_premium || !chapter.kind.eq_ignore_ascii_case("PREMIUM"));
    unique.sort_by(|left, right| {
        right
            .number
            .partial_cmp(&left.number)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    unique
        .into_iter()
        .map(|chapter| chapter.to_schapter(slug))
        .collect()
}

pub(crate) fn chapter_with_images(
    doc: &Html,
    chapter_number: f64,
) -> Result<Vec<crate::dto::ImageDto>, SourceError> {
    let flight = Flight::from_document(doc);
    let found = flight
        .find_objects(&["number", "type"])
        .into_iter()
        .filter_map(|object| serde_json::from_value::<NextChapterDto>(Value::Object(object)).ok())
        .find(|chapter| {
            chapter.number.to_bits() == chapter_number.to_bits() && !chapter.images.is_empty()
        });
    found
        .map(|chapter| chapter.images)
        .ok_or_else(|| SourceError::Other("Aucune image trouvée pour ce chapitre".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_are_read_from_the_element_before_the_title() {
        let html = concat!(
            "<div class=\"space-y-2\"><div><span>Manga</span><span>En cours</span></div>",
            "<h1>Title</h1></div>"
        );
        let doc = Html::parse_document(html);
        assert_eq!(badges(&doc), vec!["Manga", "En cours"]);
    }

    #[test]
    fn chapters_are_deduplicated_filtered_and_sorted() {
        let objects: Vec<Map<String, Value>> = vec![
            serde_json::json!({"number": 2, "title": "Deux", "type": "NORMAL"}),
            serde_json::json!({"number": 2, "title": "Deux bis", "type": "NORMAL"}),
            serde_json::json!({"number": 3, "title": "Trois", "type": "PREMIUM"}),
            serde_json::json!({"number": 1, "title": "Un", "type": "NORMAL"}),
            serde_json::json!({"number": "bad", "type": "NORMAL"}),
        ]
        .into_iter()
        .filter_map(|value| match value {
            Value::Object(map) => Some(map),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_) => None,
        })
        .collect();
        let free = chapters_from_maps(objects.clone(), false, "slug");
        assert_eq!(
            free.iter()
                .map(|chapter| chapter.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Chapitre 2 : Deux", "Chapitre 1 : Un"]
        );
        let all = chapters_from_maps(objects, true, "slug");
        assert_eq!(all.len(), 3);
        assert_eq!(all.first().unwrap().name, "🔒 Chapitre 3 : Trois");
    }
}
