use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{Page, SChapter, SourceError};
use regex::Regex;
use serde_json::{Map, Value};

pub(crate) const BASE_URL: &str = "https://lanortrad.com";

static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})$").ok());

#[must_use]
pub(crate) fn status_code(status: &str) -> i32 {
    match status.to_lowercase().as_str() {
        "en cours" => 1,
        "terminé" => 2,
        "en pause" => 6,
        _ => 0,
    }
}

#[must_use]
pub(crate) fn strip_prefix_slash(value: &str) -> &str {
    value.strip_prefix('/').unwrap_or(value)
}

#[must_use]
pub(crate) fn slugify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if let Some(base) = ascii_base(ch) {
            out.push(base);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_lowercase()
}

fn ascii_base(ch: char) -> Option<char> {
    let base = match ch {
        'a'..='z' | 'A'..='Z' | '0'..='9' => return Some(ch),
        'à'..='å' | 'À'..='Å' | 'ā' | 'Ă' | 'ă' | 'Ą' | 'ą' | 'Æ' => 'a',
        'è'..='ë' | 'È'..='Ë' | 'Ē' | 'ē' | 'Ĕ' | 'ĕ' | 'Ė' | 'ė' | 'Ę' | 'ę' | 'Ě' | 'ě' => {
            'e'
        }
        'ì'..='ï' | 'Ì'..='Ï' | 'Ĩ' | 'ĩ' | 'Ī' | 'ī' | 'Ĭ' | 'ĭ' | 'Į' | 'į' | 'İ' => {
            'i'
        }
        'ò'..='ö' | 'Ò'..='Ö' | 'Ō' | 'ō' | 'Ŏ' | 'ŏ' | 'Ő' | 'ő' => 'o',
        'ù'..='ü' | 'Ù'..='Ü' | 'Ũ' | 'ũ' | 'Ū' | 'ū' | 'Ŭ' | 'ŭ' | 'Ů' | 'ů' | 'Ű' | 'ű' => {
            'u'
        }
        'ý' | 'ÿ' | 'Ý' | 'Ÿ' | 'Ŷ' | 'ŷ' => 'y',
        'ñ' | 'Ñ' | 'Ń' | 'ń' | 'Ņ' | 'ņ' | 'Ň' | 'ň' => 'n',
        'ç' | 'Ç' | 'Ć' | 'ć' | 'Ĉ' | 'ĉ' | 'Ċ' | 'ċ' | 'Č' | 'č' => 'c',
        'ś' | 'Ś' | 'Ŝ' | 'ŝ' | 'Ş' | 'ş' | 'Š' | 'š' => 's',
        'ź' | 'Ź' | 'Ż' | 'ż' | 'Ž' | 'ž' => 'z',
        'Ĝ' | 'ĝ' | 'Ğ' | 'ğ' | 'Ġ' | 'ġ' | 'Ģ' | 'ģ' => 'g',
        'Ĥ' | 'ĥ' | 'Ħ' | 'ħ' => 'h',
        'Ĵ' | 'ĵ' => 'j',
        'Ķ' | 'ķ' => 'k',
        'Ĺ' | 'ĺ' | 'Ļ' | 'ļ' | 'Ľ' | 'ľ' | 'Ŀ' | 'ŀ' => 'l',
        'Ŕ' | 'ŕ' | 'Ŗ' | 'ŗ' | 'Ř' | 'ř' => 'r',
        'Ţ' | 'ţ' | 'Ť' | 'ť' | 'Ŧ' | 'ŧ' => 't',
        'Ŵ' | 'ŵ' => 'w',
        _ => return None,
    };
    Some(base)
}

#[must_use]
pub(crate) fn object_of(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

#[must_use]
pub(crate) fn array_of(value: Option<&Value>) -> Option<&Vec<Value>> {
    value.and_then(Value::as_array)
}

#[must_use]
pub(crate) fn string_of(value: Option<&Value>) -> Option<String> {
    value.and_then(|value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    })
}

fn string_field(map: &Map<String, Value>, key: &str) -> String {
    string_of(map.get(key)).unwrap_or_default()
}

#[must_use]
pub(crate) fn parse_date(raw: Option<&str>) -> i64 {
    let Some(expression) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = raw.and_then(|raw| expression.captures(raw)) else {
        return 0;
    };
    let number = |index: usize| {
        captures
            .get(index)
            .and_then(|m| m.as_str().parse::<u32>().ok())
    };
    let (Some(year), Some(month), Some(day)) = (number(1), number(2), number(3)) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(i32::try_from(year).unwrap_or(0), month, day) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn chapter_from_entry(series_id: &str, entry: &Value) -> Option<SChapter> {
    let item = entry.as_array()?;
    let number = string_of(item.first())?;
    let options = match item.get(2) {
        None => None,
        Some(value) => Some(value.as_object()?),
    };
    let date = options.and_then(|options| string_of(options.get("d")));
    Some(SChapter {
        url: format!("{series_id}/{number}"),
        name: format!("Chapitre {number}"),
        chapter_number: number.parse::<f32>().unwrap_or(-1.0),
        date_upload: parse_date(date.as_deref()),
        ..SChapter::default()
    })
}

pub(crate) fn build_chapters(
    series_id: &str,
    index: &Map<String, Value>,
    series_type: Option<&str>,
) -> Vec<SChapter> {
    let Some(series) = object_of(index.get(series_id)) else {
        return Vec::new();
    };
    let Some(entries) = array_of(series.get("c")) else {
        return Vec::new();
    };
    let mut chapters: Vec<SChapter> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for entry in entries {
        if let Some(chapter) = chapter_from_entry(series_id, entry) {
            if seen.contains(&chapter.url) {
                continue;
            }
            seen.push(chapter.url.clone());
            chapters.push(chapter);
        }
    }
    chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
    if series_type.is_some_and(|kind| kind.eq_ignore_ascii_case("oneshot")) {
        let Some(mut oneshot) = chapters.into_iter().next() else {
            return Vec::new();
        };
        "Oneshot".clone_into(&mut oneshot.name);
        return vec![oneshot];
    }
    chapters
}

fn find_folder(entries: &[Value], default_prefix: &str, number: &str) -> Option<String> {
    for entry in entries {
        let Some(item) = entry.as_array() else {
            continue;
        };
        if string_of(item.first()).as_deref() != Some(number) {
            continue;
        }
        let options = item.get(2).and_then(Value::as_object);
        let folder = options
            .and_then(|options| string_of(options.get("f")))
            .or_else(|| {
                let prefix = options
                    .and_then(|options| string_of(options.get("p")))
                    .unwrap_or_else(|| default_prefix.to_owned());
                Some(format!("{prefix}{number}"))
            });
        return folder;
    }
    None
}

fn encode_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[must_use]
pub(crate) fn build_image_url(series_id: &str, folder: &str, file: &str) -> String {
    let mut segments = vec!["Manga".to_owned(), series_id.to_owned()];
    segments.extend(folder.split('/').map(str::to_owned));
    segments.push(file.to_owned());
    let encoded = segments
        .iter()
        .map(|segment| encode_path_segment(segment))
        .collect::<Vec<_>>()
        .join("/");
    format!("{BASE_URL}/{encoded}")
}

pub(crate) fn page_list(
    chapter_url: &str,
    index: &Map<String, Value>,
    page_files: &HashMap<String, String>,
    pages_file: &Value,
) -> Vec<Page> {
    let (Some(series_id), Some(number)) = (
        chapter_url.rsplit_once('/').map(|(head, _)| head),
        chapter_url.rsplit_once('/').map(|(_, tail)| tail),
    ) else {
        return Vec::new();
    };
    if !page_files.contains_key(series_id) {
        return Vec::new();
    }
    let Some(series) = object_of(index.get(series_id)) else {
        return Vec::new();
    };
    let default_prefix = string_field(series, "p");
    let Some(entries) = array_of(series.get("c")) else {
        return Vec::new();
    };
    let Some(folder) = find_folder(entries, &default_prefix, number) else {
        return Vec::new();
    };
    let Some(files) = object_of(pages_file.get(number))
        .and_then(|entry| array_of(entry.get("f")))
        .map(|files| {
            files
                .iter()
                .filter_map(|file| string_of(Some(file)))
                .collect::<Vec<_>>()
        })
    else {
        return Vec::new();
    };
    files
        .iter()
        .enumerate()
        .map(|(position, file)| Page {
            index: i32::try_from(position).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(build_image_url(series_id, &folder, file)),
            music_key: None,
        })
        .collect()
}

pub(crate) fn parse_page_file(body: &str) -> Result<Value, SourceError> {
    crate::js::page_file_json(body)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn slugs_drop_accents_and_symbols() {
        assert_eq!(slugify("Tougen Anki"), "tougen-anki");
        assert_eq!(slugify("Éclat d'Étoile"), "eclat-d-etoile");
        assert_eq!(slugify("  Ça va?  "), "ca-va");
        assert_eq!(slugify("ß"), "");
    }

    #[test]
    fn image_urls_encode_each_segment() {
        assert_eq!(
            build_image_url("Tougen Anki", "Chapitres/Chapitre 256", "001.webp"),
            "https://lanortrad.com/Manga/Tougen%20Anki/Chapitres/Chapitre%20256/001.webp"
        );
    }

    #[test]
    fn chapter_dates_use_the_system_zone() {
        assert_eq!(parse_date(Some("2026-10-17")), 1_792_170_000_000);
        assert_eq!(parse_date(Some("17/10/2026")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn chapters_are_sorted_deduped_and_collapsed_for_oneshots() {
        let index = json!({
            "Series": {
                "p": "Chapitres/Chapitre ",
                "c": [["2", 10, {"d": "2026-09-12"}], ["1", 10], ["2", 10]]
            }
        });
        let Some(map) = index.as_object() else {
            return;
        };
        let chapters = build_chapters("Series", map, None);
        let urls: Vec<&str> = chapters
            .iter()
            .map(|chapter| chapter.url.as_str())
            .collect();
        assert_eq!(urls, ["Series/2", "Series/1"]);
        assert_eq!(chapters.first().unwrap().name, "Chapitre 2");
        assert_eq!(chapters.get(1).unwrap().chapter_number, 1.0);
        let oneshot = build_chapters("Series", map, Some("OneShot"));
        assert_eq!(oneshot.len(), 1);
        assert_eq!(oneshot.first().unwrap().name, "Oneshot");
        assert_eq!(oneshot.first().unwrap().url, "Series/2");
    }

    #[test]
    fn folders_fall_back_to_the_default_prefix() {
        let entries = vec![
            json!(["256", 18, {"w": 836}]),
            json!(["255", 22, {"f": "Chapitres/Chapitre 0"}]),
        ];
        assert_eq!(
            find_folder(&entries, "Chapitres/Chapitre ", "256").as_deref(),
            Some("Chapitres/Chapitre 256")
        );
        assert_eq!(
            find_folder(&entries, "Chapitres/Chapitre ", "255").as_deref(),
            Some("Chapitres/Chapitre 0")
        );
        assert_eq!(find_folder(&entries, "Chapitres/Chapitre ", "999"), None);
    }
}
