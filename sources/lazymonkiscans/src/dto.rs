use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::Value;

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub title: String,
    #[serde(rename = "coverUrl")]
    pub cover_url: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub status: Option<String>,
    #[serde(rename = "ratingAvg")]
    pub rating_avg: Option<f64>,
    #[serde(rename = "ratingCount")]
    pub rating_count: Option<i32>,
    #[serde(default)]
    pub views: i64,
    #[serde(rename = "createdAt")]
    pub created_at: Option<Value>,
}

impl MangaDto {
    pub(crate) fn created_at_millis(&self) -> i64 {
        millis(self.created_at.as_ref())
    }

    #[must_use]
    pub(crate) fn to_s_manga(&self, id: &str, cover_url: Option<&str>) -> SManga {
        SManga {
            url: format!("/?view=manga&manga={id}"),
            title: Some(self.title.clone()),
            thumbnail_url: cover_url.map(str::to_owned),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_s_manga_details(&self, id: &str, cover_url: Option<&str>) -> SManga {
        let mut manga = self.to_s_manga(id, cover_url);
        let votes = self.rating_count.unwrap_or(0);
        let mut sections = Vec::new();
        if votes > 0
            && let Some(rating) = self.rating_avg.filter(|value| value.is_finite())
        {
            sections.push(rating_text(rating, 5.0, votes));
            manga.rating = ext_common::metadata::rating_from_scale(rating, 5.0, Some(votes));
        }
        if let Some(description) = self.description.as_deref().map(str::trim)
            && !description.is_empty()
        {
            sections.push(escape_markdown(description));
        }
        manga.description = (!sections.is_empty()).then(|| sections.join("\n\n"));
        manga.genre = Some(self.genres.join(", ")).filter(|joined| !joined.is_empty());
        manga.status = match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => STATUS_ONGOING,
            Some("completed") => STATUS_COMPLETED,
            Some("hiatus") => STATUS_ON_HIATUS,
            _ => 0,
        };
        manga
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "mangaId")]
    pub manga_id: String,
    number: Option<Value>,
    #[serde(rename = "chapterNumber")]
    chapter_number: Option<Value>,
    title: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "createdAt")]
    created_at: Option<Value>,
}

impl ChapterDto {
    pub(crate) fn created_at_millis(&self) -> i64 {
        millis(self.created_at.as_ref())
    }

    #[must_use]
    pub(crate) fn list_order(&self) -> f32 {
        scalar_text(self.chapter_number.as_ref())
            .and_then(|text| text.parse::<f32>().ok())
            .filter(|value| value.is_finite())
            .unwrap_or(0.0)
    }

    #[must_use]
    pub(crate) fn to_s_chapter(&self, id: &str) -> SChapter {
        let number_text: Option<String> = [self.number.as_ref(), self.chapter_number.as_ref()]
            .into_iter()
            .find_map(|value| {
                let text = scalar_text(value)?;
                text.parse::<f32>()
                    .ok()
                    .filter(|number| number.is_finite())
                    .map(|_| text)
            });
        let mut parts = Vec::new();
        if let Some(number) = &number_text {
            parts.push(format!("Chapter {number}"));
        }
        if let Some(title) = self.title.as_deref().filter(|title| !title.is_empty()) {
            parts.push(title.to_owned());
        }
        let name = if parts.is_empty() {
            "Chapter".to_owned()
        } else {
            parts.join(": ")
        };
        let chapter_number = number_text
            .as_deref()
            .and_then(|text| text.parse::<f32>().ok())
            .unwrap_or(-1.0);
        let number = number_text
            .as_deref()
            .and_then(|text| text.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map(ext_common::metadata::chapter_number_string);
        SChapter {
            url: format!("/?view=reader&manga={}&chapter={id}", self.manga_id),
            name,
            chapter_number,
            number,
            date_upload: millis(self.created_at.as_ref()),
            scanlator: (self.kind.as_deref() == Some("mtl")).then(|| "MTL".to_owned()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    #[serde(default)]
    pages: Vec<Value>,
    pub source: Option<String>,
    #[serde(rename = "externalId")]
    pub external_id: Option<String>,
}

impl ChapterPagesDto {
    #[must_use]
    pub(crate) fn image_urls(&self) -> Vec<String> {
        self.pages
            .iter()
            .filter_map(|page| match page {
                Value::Object(fields) => fields.get("imageUrl").and_then(scalar),
                other @ (Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Array(_)) => scalar(other),
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct AtHomeDto {
    #[serde(rename = "baseUrl")]
    base_url: String,
    chapter: AtHomeChapterDto,
}

#[derive(Deserialize)]
struct AtHomeChapterDto {
    hash: String,
    #[serde(default)]
    data: Vec<String>,
}

impl AtHomeDto {
    #[must_use]
    pub(crate) fn image_urls(&self) -> Vec<String> {
        self.chapter
            .data
            .iter()
            .map(|page| format!("{}/data/{}/{}", self.base_url, self.chapter.hash, page))
            .collect()
    }
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(boolean) => Some(boolean.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn scalar_text(value: Option<&Value>) -> Option<String> {
    value.and_then(scalar)
}

fn millis(value: Option<&Value>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    match value {
        Value::Number(number) => number.as_i64().unwrap_or(0),
        Value::String(text) => text
            .parse::<i64>()
            .ok()
            .or_else(|| {
                DateTime::parse_from_rfc3339(text)
                    .ok()
                    .map(|date| date.timestamp_millis())
            })
            .unwrap_or(0),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => 0,
    }
}

fn rating_text(rating: f64, max: f64, votes: i32) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is an integral count clamped to 0..=10"
    )]
    let halves = ((rating * 10.0 / max - 0.5).ceil() as i64).clamp(0, 10);
    let mut stars = String::new();
    for _ in 0..halves / 2 {
        stars.push('★');
    }
    if halves % 2 == 1 {
        stars.push('✬');
    }
    for _ in 0..5 - (halves + 1) / 2 {
        stars.push('☆');
    }
    format!("{stars} {} ({votes})", number_text(rating))
}

fn number_text(value: f64) -> String {
    let mut text = format!("{value:.2}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

fn escape_markdown(text: &str) -> String {
    let mut escaped = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            escaped.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        if starts_a_block(line) {
            escaped.push('\\');
        }
        for character in line.chars() {
            if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
                escaped.push('\\');
            }
            escaped.push(character);
        }
    }
    escaped
}

fn starts_a_block(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let Some(&first) = chars.first() else {
        return false;
    };
    match first {
        '>' => true,
        '~' => chars.iter().all(|character| *character == '~'),
        '#' => {
            let hashes = chars
                .iter()
                .take_while(|character| **character == '#')
                .count();
            hashes <= 6 && chars.get(hashes).is_none_or(|next| next.is_whitespace())
        }
        '-' | '+' | '=' | ':' | '|' => chars
            .iter()
            .all(|character| matches!(*character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t')),
        _ => {
            let digits = chars
                .iter()
                .take_while(|character| character.is_ascii_digit())
                .count();
            (1..=9).contains(&digits)
                && chars
                    .get(digits)
                    .is_some_and(|next| matches!(*next, '.' | ')'))
                && chars
                    .get(digits + 1)
                    .is_none_or(|next| next.is_whitespace())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chapter(value: Value) -> ChapterDto {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn chapter_name_uses_the_first_numeric_number() {
        let dto = chapter(json!({
            "mangaId": "m1",
            "number": "12.5",
            "chapterNumber": "99",
            "title": "A Title",
            "type": "mtl",
            "createdAt": "2026-01-02T03:04:05.000Z",
        }));
        let chapter = dto.to_s_chapter("c1");
        assert_eq!(chapter.name, "Chapter 12.5: A Title");
        assert_eq!(chapter.chapter_number, 12.5);
        assert_eq!(chapter.scanlator.as_deref(), Some("MTL"));
        assert_eq!(chapter.date_upload, 1_767_323_045_000);
        assert_eq!(chapter.url, "/?view=reader&manga=m1&chapter=c1");
    }

    #[test]
    fn chapter_name_falls_back_to_chapter_and_skips_nan() {
        let dto = chapter(json!({
            "mangaId": "m1",
            "chapterNumber": "NaN",
            "title": "",
            "createdAt": 1_700_000_000_000_i64,
        }));
        let chapter = dto.to_s_chapter("c2");
        assert_eq!(chapter.name, "Chapter");
        assert_eq!(chapter.chapter_number, -1.0);
        assert!(chapter.scanlator.is_none());
        assert_eq!(chapter.date_upload, 1_700_000_000_000);
    }

    #[test]
    fn list_order_ignores_non_finite_numbers() {
        let dto = chapter(json!({"mangaId": "m1", "chapterNumber": "Infinity"}));
        assert_eq!(dto.list_order(), 0.0);
        let dto = chapter(json!({"mangaId": "m1", "chapterNumber": "3.25"}));
        assert_eq!(dto.list_order(), 3.25);
    }

    #[test]
    fn markdown_rating_and_description_are_separated() {
        let dto: MangaDto = serde_json::from_value(json!({
            "title": "T",
            "description": "  *hi*\n\n# not a heading  ",
            "genres": ["Action", "Drama"],
            "status": "ONGOING",
            "ratingAvg": 4.5,
            "ratingCount": 10,
            "views": 3,
        }))
        .unwrap();
        let manga = dto.to_s_manga_details("id", None);
        let description = manga.description.unwrap();
        assert!(description.starts_with("★"), "{description}");
        assert!(
            description.ends_with("\\*hi\\*\n\n\\# not a heading"),
            "{description}"
        );
        assert_eq!(manga.genre.as_deref(), Some("Action, Drama"));
        assert_eq!(manga.status, STATUS_ONGOING);
    }
}
