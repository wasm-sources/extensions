use std::sync::LazyLock;

use chrono::{NaiveDateTime, TimeZone, Utc};
use ext_common::api::SChapter;
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) const MANGA_ID: &str = "mangaId";

static NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"第(\d+(?:\.\d+)?)(?:-\d+)?[话話回]").ok());

#[derive(Deserialize)]
pub(crate) struct ChaptersDto {
    data: DataDto,
}

impl ChaptersDto {
    pub(crate) fn into_schapter_list(self) -> Vec<SChapter> {
        self.data
            .chapters
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(ChapterDto::into_schapter)
            .collect()
    }
}

#[derive(Deserialize)]
struct DataDto {
    chapters: Option<Vec<ChapterDto>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: i32,
    content_id: i32,
    chapter_name: String,
    created_at: String,
}

impl ChapterDto {
    fn into_schapter(self) -> SChapter {
        let parsed = NUMBER_RE
            .as_ref()
            .and_then(|re| re.captures(&self.chapter_name))
            .and_then(|cap| cap.get(1))
            .and_then(|m| m.as_str().parse::<f64>().ok());
        let (chapter_number, number) = match parsed {
            Some(num) => {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter chapter_number is f32"
                )]
                let as_f32 = num as f32;
                (as_f32, Some(chapter_number_string(num)))
            }
            None => (-1.0, Some("nan".to_owned())),
        };
        let date_upload = parse_utc_datetime(&self.created_at);
        let mut memo = Map::new();
        memo.insert(MANGA_ID.to_owned(), Value::from(self.content_id));
        SChapter {
            url: self.id.to_string(),
            name: self.chapter_name,
            chapter_number,
            date_upload,
            memo,
            number,
            ..SChapter::default()
        }
    }
}

fn parse_utc_datetime(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    Utc.from_utc_datetime(&naive).timestamp_millis()
}

#[derive(Clone)]
pub(crate) struct TagDto {
    pub(crate) name: String,
    pub(crate) id: String,
}
