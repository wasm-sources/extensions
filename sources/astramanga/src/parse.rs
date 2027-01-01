use std::fmt::Write as _;

use ext_common::api::{SChapter, SManga};
use serde_json::{Map, Value};

use crate::date::instant_millis;
use crate::dto::{Chapter, Title};

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_UNKNOWN: i32 = 0;

fn cover_url(title: &Title, media_url: &str) -> Option<String> {
    let path = title
        .cover_image
        .as_deref()
        .or_else(|| title.cover_versions.as_ref().and_then(|c| c.mid.as_deref()))
        .or_else(|| {
            title
                .cover_versions
                .as_ref()
                .and_then(|c| c.high.as_deref())
        })?;
    Some(format!("{media_url}/{path}"))
}

fn id_memo(id: i64) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::from(id));
    memo
}

pub(crate) fn to_smanga(title: &Title, media_url: &str) -> SManga {
    SManga {
        url: title.slug.clone(),
        title: Some(title.name.clone()),
        thumbnail_url: cover_url(title, media_url),
        initialized: false,
        memo: id_memo(title.id),
        ..SManga::default()
    }
}

pub(crate) fn to_smanga_details(title: &Title, media_url: &str) -> SManga {
    let genres = genres(title);
    SManga {
        url: title.slug.clone(),
        title: Some(title.name.clone()),
        thumbnail_url: cover_url(title, media_url),
        author: title
            .publishing_house
            .as_ref()
            .and_then(|house| house.name.clone())
            .or_else(|| {
                title
                    .publishers
                    .as_ref()
                    .and_then(|publishers| publishers.first())
                    .and_then(|publisher| publisher.name.clone())
            }),
        description: Some(description(title)),
        alt_titles: title
            .secondary_name
            .iter()
            .chain(title.alternative_names.iter().flatten())
            .cloned()
            .collect(),
        original_language: title
            .kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        extra_info: [("Год выпуска", title.year.map(|v| v.to_string()))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        genre: Some(genres.join(", ")),
        genres,
        status: parse_status(title.status.as_deref()),
        initialized: true,
        memo: id_memo(title.id),
        ..SManga::default()
    }
}

fn description(title: &Title) -> String {
    let mut out = String::new();
    if let Some(secondary) = title.secondary_name.as_deref()
        && !secondary.trim().is_empty()
    {
        let _formatted = writeln!(out, "Альт. название: {secondary}");
    }
    if let Some(names) = title.alternative_names.as_ref()
        && !names.is_empty()
    {
        let _formatted = writeln!(out, "Другие названия: {}", names.join(", "));
    }
    if let Some(year) = title.year {
        let _formatted = writeln!(out, "Год выпуска: {year}");
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(title.description.as_deref().map_or("", str::trim));
    out.trim().to_owned()
}

fn genres(title: &Title) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    if let Some(kind) = title.kind.as_deref() {
        values.push(type_name(kind).to_owned());
    }
    for group in [title.genres.as_deref(), title.tags.as_deref()]
        .into_iter()
        .flatten()
    {
        for item in group {
            if let Some(name) = item.name.as_deref() {
                values.push(name.to_owned());
            }
        }
    }
    let mut distinct: Vec<&str> = Vec::new();
    for value in &values {
        let trimmed = value.as_str();
        if !trimmed.trim().is_empty() && !distinct.contains(&trimmed) {
            distinct.push(trimmed);
        }
    }
    distinct.into_iter().map(str::to_owned).collect()
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("paused") => STATUS_ON_HIATUS,
        Some("frozen" | "discontinued") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn type_name(kind: &str) -> &str {
    match kind {
        "manga" => "Манга",
        "manhwa" => "Манхва",
        "manhua" => "Маньхуа",
        "comics" => "Комикс",
        other => other,
    }
}

pub(crate) fn number_text(number: f64) -> String {
    number.to_string()
}

fn is_plain_chapter_name(name: &str) -> bool {
    name.strip_prefix("Глава ").is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
    })
}

pub(crate) fn to_schapter(chapter: &Chapter, slug: &str, translator: Option<&str>) -> SChapter {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let number = chapter.number as f32;
    let text = number_text(chapter.number);
    let mut name = String::new();
    if let Some(volume) = chapter.volume_number {
        let _formatted = write!(name, "Том {volume} ");
    }
    let _formatted = write!(name, "Глава {text}");
    if let Some(extra) = chapter.name.as_deref()
        && !extra.trim().is_empty()
        && !is_plain_chapter_name(extra)
    {
        let _formatted = write!(name, " — {extra}");
    }
    SChapter {
        url: format!("{slug}/{text}/{}", chapter.id),
        name,
        number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
        volume: chapter.volume_number.map(|v| v.to_string()),
        scanlators: translator
            .filter(|s| !s.trim().is_empty())
            .into_iter()
            .map(str::to_owned)
            .collect(),
        chapter_number: number,
        scanlator: translator
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned),
        date_upload: instant_millis(chapter.published_at.as_deref()),
        ..SChapter::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn title(value: Value) -> Title {
        serde_json::from_value(value).expect("title")
    }

    fn chapter(value: Value) -> Chapter {
        serde_json::from_value(value).expect("chapter")
    }

    #[test]
    fn builds_the_alternate_title_block() {
        let parsed = title(json!({
            "id": 1,
            "slug": "s",
            "name": "N",
            "secondary_name": "Alt",
            "alternative_names": ["A", "B"],
            "year": 2021,
            "description": "  body  ",
        }));
        assert_eq!(
            description(&parsed),
            "Альт. название: Alt\nДругие названия: A, B\nГод выпуска: 2021\n\nbody"
        );
        assert_eq!(title(json!({"id":1,"slug":"s","name":"n"})).year, None);
        assert_eq!(
            description(&title(json!({"id":1,"slug":"s","name":"n"}))),
            ""
        );
    }

    #[test]
    fn joins_type_genres_and_tags_without_duplicates() {
        let parsed = title(json!({
            "id": 1,
            "slug": "s",
            "name": "n",
            "type": "manhwa",
            "genres": [{"name": "Драма"}, {"name": " "}],
            "tags": [{"name": "Драма"}, {"name": null}],
        }));
        assert_eq!(genres(&parsed), ["Манхва", "Драма"]);
        assert_eq!(type_name("comics"), "Комикс");
        assert_eq!(type_name("other"), "other");
    }

    #[test]
    fn maps_statuses() {
        assert_eq!(parse_status(Some("ongoing")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("completed")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("paused")), STATUS_ON_HIATUS);
        assert_eq!(parse_status(Some("frozen")), STATUS_CANCELLED);
        assert_eq!(parse_status(Some("discontinued")), STATUS_CANCELLED);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }

    #[test]
    fn names_chapters_with_volume_and_skips_plain_titles() {
        let plain = chapter(json!({
            "id": 7,
            "number": 176,
            "volume_number": 4,
            "name": "Глава 176",
        }));
        let built = to_schapter(&plain, "slug", Some("Fourth Wall"));
        assert_eq!(built.url, "slug/176/7");
        assert_eq!(built.name, "Том 4 Глава 176");
        assert_eq!(built.scanlator.as_deref(), Some("Fourth Wall"));
        assert!((built.chapter_number - 176.0).abs() < f32::EPSILON);

        let extra = chapter(json!({"id": 1, "number": 12.5, "name": "Finale"}));
        let built = to_schapter(&extra, "slug", Some("  "));
        assert_eq!(built.url, "slug/12.5/1");
        assert_eq!(built.name, "Глава 12.5 — Finale");
        assert_eq!(built.scanlator, None);
    }

    #[test]
    fn drops_numeric_suffixes_from_chapter_numbers() {
        assert_eq!(number_text(176.0), "176");
        assert_eq!(number_text(12.5), "12.5");
    }

    #[test]
    fn keeps_cover_versions_as_a_fallback() {
        let parsed = title(json!({
            "id": 1,
            "slug": "s",
            "name": "n",
            "cover_versions": {"mid": "m.jpg", "high": "h.jpg"},
        }));
        assert_eq!(
            cover_url(&parsed, "https://x/media"),
            Some("https://x/media/m.jpg".to_owned())
        );
    }
}
