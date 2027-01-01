use chrono::{NaiveDateTime, Utc};
use ext_common::api::{SChapter, SManga};
use serde_json::{Map, Value};

use crate::dto::{Chapter, Work};

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_UNKNOWN: i32 = 0;

fn format_of(work: &Work) -> Option<&str> {
    work.content_type
        .as_deref()
        .or(work.kind.as_deref())
        .filter(|value| !value.is_empty())
}

pub(crate) fn to_smanga(work: &Work) -> SManga {
    let mut genres: Vec<&str> = Vec::new();
    if let Some(format) = format_of(work) {
        genres.push(format);
    }
    for genre in work.genres.as_deref().unwrap_or_default() {
        if !genres.contains(&genre.as_str()) {
            genres.push(genre);
        }
    }
    let joined = genres.join(", ");
    SManga {
        url: work.id.clone(),
        title: Some(work.title.clone()),
        thumbnail_url: work.cover_url.clone(),
        author: work.author.clone().filter(|value| !value.is_empty()),
        artist: work.artist.clone().filter(|value| !value.is_empty()),
        genre: (!joined.is_empty()).then_some(joined),
        status: status_of(work.status.as_deref()),
        alt_titles: [
            work.original_name.clone(),
            work.english_title.clone(),
            work.native_title.clone(),
        ]
        .into_iter()
        .flatten()
        .collect(),
        original_language: work
            .kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        extra_info: [
            ("País de origem", work.origin_country.clone()),
            ("Ano", work.release_year.map(|v| v.to_string())),
            (
                "Editora",
                work.publisher.as_ref().and_then(|p| p.name.clone()),
            ),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect(),
        external_links: work
            .publisher
            .iter()
            .filter_map(|p| {
                let url = p.work_url.clone()?;
                Some(ext_common::api::ExternalLink {
                    label: p
                        .name
                        .clone()
                        .filter(|v| !v.trim().is_empty())
                        .unwrap_or_else(|| url.clone()),
                    url,
                    language: None,
                })
            })
            .collect(),
        description: description(work),
        ..SManga::default()
    }
}

fn status_of(status: Option<&str>) -> i32 {
    match status.map(|value| value.trim().to_lowercase()).as_deref() {
        Some("em lançamento" | "lançando") => STATUS_ONGOING,
        Some("completo") => STATUS_COMPLETED,
        Some("hiatus" | "hiato") => STATUS_ON_HIATUS,
        Some("cancelado") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn description(work: &Work) -> Option<String> {
    let mut facts: Vec<String> = Vec::new();
    if let Some(country) = work
        .origin_country
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        facts.push(country.to_owned());
    }
    if let Some(year) = work.release_year {
        facts.push(year.to_string());
    }
    if let Some(name) = work
        .publisher
        .as_ref()
        .and_then(|publisher| publisher.name.as_deref())
        .filter(|value| !value.is_empty())
    {
        facts.push(name.to_owned());
    }
    let mut alternates: Vec<&str> = Vec::new();
    for name in [
        work.original_name.as_deref(),
        work.english_title.as_deref(),
        work.native_title.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if !name.is_empty()
            && !name.eq_ignore_ascii_case(&work.title)
            && !alternates.contains(&name)
        {
            alternates.push(name);
        }
    }
    let alt_block = (!alternates.is_empty()).then(|| {
        let lines = alternates
            .iter()
            .map(|name| format!("- {name}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("**Títulos alternativos:**\n{lines}")
    });
    let link = work.publisher.as_ref().and_then(|publisher| {
        let url = publisher
            .work_url
            .as_deref()
            .filter(|value| !value.is_empty())?;
        let name = publisher
            .name
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or(url);
        Some(format!("**Links:**\n- [{name}]({url})"))
    });
    let sections = [
        Some(facts.join(" · ")),
        Some(work.synopsis.clone().unwrap_or_default()),
        alt_block,
        link,
    ];
    let joined = sections
        .into_iter()
        .flatten()
        .filter(|section| !section.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!joined.is_empty()).then_some(joined)
}

fn display_number(number: f64) -> String {
    number.to_string()
}

pub(crate) fn posted_at_millis(posted_at: Option<&str>) -> i64 {
    let Some(text) = posted_at else {
        return 0;
    };
    if text.ends_with('Z') {
        return chrono::DateTime::parse_from_rfc3339(text)
            .map_or(0, |date| date.timestamp_millis());
    }
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .ok()
        .and_then(|date| date.and_local_timezone(Utc).single())
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn to_schapter(chapter: &Chapter, manga_key: &str) -> SChapter {
    let number = display_number(chapter.number);
    let chapter_name = format!("Capítulo {number}");
    let mut name = chapter_name.clone();
    if let Some(title) = chapter.title.as_deref()
        && !title.is_empty()
        && title != chapter_name
    {
        name.push_str(": ");
        name.push_str(title);
    }
    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::from(manga_key));
    memo.insert("number".to_owned(), Value::from(number.clone()));
    memo.insert("locked".to_owned(), Value::Bool(chapter.access_locked));
    SChapter {
        url: format!("{manga_key}/{number}"),
        name,
        number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
        content_access: if chapter.access_locked {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        chapter_number: chapter.number as f32,
        date_upload: posted_at_millis(chapter.posted_at.as_deref()),
        memo,
        ..SChapter::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn work(value: Value) -> Work {
        serde_json::from_value(value).expect("work")
    }

    #[test]
    fn builds_the_description_sections_in_order() {
        let parsed = work(json!({
            "id": "k",
            "title": "Título",
            "originalName": "Original",
            "englishTitle": "Titulo",
            "nativeTitle": "원제",
            "synopsis": "sinopse",
            "originCountry": "Coreia",
            "releaseYear": 2025,
            "publisher": {"name": "Naver", "workUrl": "https://x/y"},
        }));
        assert_eq!(
            description(&parsed).as_deref(),
            Some(
                "Coreia · 2025 · Naver\n\nsinopse\n\n**Títulos alternativos:**\n- Original\n- Titulo\n- 원제\n\n**Links:**\n- [Naver](https://x/y)"
            )
        );
    }

    #[test]
    fn maps_statuses() {
        assert_eq!(status_of(Some("Em Lançamento")), STATUS_ONGOING);
        assert_eq!(status_of(Some("completo")), STATUS_COMPLETED);
        assert_eq!(status_of(Some("Hiato")), STATUS_ON_HIATUS);
        assert_eq!(status_of(Some("Cancelado")), STATUS_CANCELLED);
        assert_eq!(status_of(None), STATUS_UNKNOWN);
    }

    #[test]
    fn formats_chapters_with_lock_and_title() {
        let parsed: Chapter = serde_json::from_value(json!({
            "number": 58.0,
            "title": "Final",
            "postedAt": "2026-11-28 19:28:00",
            "accessLocked": true,
        }))
        .expect("chapter");
        let built = to_schapter(&parsed, "key");
        assert_eq!(built.url, "key/58");
        assert_eq!(built.name, "Capítulo 58: Final");
        assert_eq!(built.content_access, ext_common::api::ContentAccess::Locked);
        assert_eq!(built.date_upload, 1_795_894_080_000);
        assert_eq!(built.memo.get("locked"), Some(&json!(true)));
    }
}
