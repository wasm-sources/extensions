use std::sync::LazyLock;

use ext_common::api::UpdateStrategy;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct SeriesListDto {
    pub series: Vec<SeriesDto>,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct LatestUpdatesDto {
    pub updates: Vec<SeriesDto>,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetailsDto {
    pub series: SeriesDto,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub id: Value,
    pub title: String,
    #[serde(rename = "cover_url", default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default, rename = "alt_names")]
    pub alt_names: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub id: i64,
    #[serde(rename = "chapter_number")]
    pub chapter_number: f32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, rename = "created_at")]
    pub created_at: Option<String>,
    #[serde(default, rename = "external_url")]
    pub external_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PageListDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "display_image")]
    pub display_image: String,
}

impl SeriesDto {
    pub(crate) fn is_novel(&self) -> bool {
        self.kind.as_deref() == Some("novel")
    }

    pub(crate) fn to_smanga(&self) -> ext_common::api::SManga {
        let mut genres: Vec<String> = Vec::new();
        if let Some(label) = self.kind.as_deref().and_then(type_label) {
            genres.push(label.to_owned());
        }
        for genre in &self.genres {
            if !genres.contains(genre) {
                genres.push(genre.clone());
            }
        }
        let genre = genres.join(", ");
        ext_common::api::SManga {
            url: value_string(&self.id),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            author: clean(self.author.as_deref()),
            artist: clean(self.artist.as_deref()),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self.alt_names.clone().into_iter().collect(),
            genres,
            rating: self
                .rating
                .and_then(|v| ext_common::metadata::rating_from_scale(v, 5.0, None)),
            description: build_description(
                self.rating,
                self.description.as_deref(),
                self.alt_names.as_deref(),
            ),
            genre: (!genre.is_empty()).then_some(genre),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl SeriesDetailsDto {
    pub(crate) fn to_chapter_list(&self, series_id: &str) -> Vec<ext_common::api::SChapter> {
        let mut chapters: Vec<&ChapterDto> = self
            .chapters
            .iter()
            .filter(|chapter| chapter.external_url.is_none())
            .collect();
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        chapters
            .into_iter()
            .map(|chapter| chapter.to_schapter(series_id))
            .collect()
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, series_id: &str) -> ext_common::api::SChapter {
        let number = self.chapter_number.to_string();
        let number = number.strip_suffix(".0").unwrap_or(&number);
        let subtitle = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .filter(|title| *title != number)
            .filter(|title| !title.eq_ignore_ascii_case(&format!("Bölüm {number}")));
        let name = match subtitle {
            Some(subtitle) => format!("Bölüm {number} - {subtitle}"),
            None => format!("Bölüm {number}"),
        };
        let mut memo = Map::new();
        memo.insert("series".to_owned(), Value::String(series_id.to_owned()));
        memo.insert("number".to_owned(), Value::String(number.to_owned()));
        ext_common::api::SChapter {
            url: self.id.to_string(),
            name,
            number: Some(self.chapter_number.to_string()),
            chapter_number: self.chapter_number,
            scanlator: None,
            date_upload: self.created_at.as_deref().map_or(0, parse_date),
            memo,
            ..Default::default()
        }
    }
}

fn value_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other @ (Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
            other.to_string()
        }
    }
}

fn clean(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn type_label(kind: &str) -> Option<&'static str> {
    match kind {
        "manga" => Some("Manga"),
        "manhwa" => Some("Manhwa"),
        "manhua" => Some("Manhua"),
        "comic" => Some("Çizgi Roman"),
        _ => None,
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing" | "current") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn build_description(
    rating: Option<f64>,
    description: Option<&str>,
    alt_names: Option<&str>,
) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(rating) = rating.filter(|value| value.is_finite()) {
        sections.push(format!(
            "{} {}",
            rating_stars(rating, 5),
            rating_number(rating)
        ));
    }
    if let Some(text) = description.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    if let Some(names) = alt_names.map(str::trim).filter(|names| !names.is_empty()) {
        sections.push(format!(
            "**Alternative Names:**\n- {}",
            escape_markdown(names)
        ));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn rating_number(rating: f64) -> String {
    let text = format!("{rating:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn rating_stars(rating: f64, max: u32) -> String {
    let halves = f64::from(max);
    let scaled = (rating * 10.0 / halves - 0.5).ceil();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is clamped to 0..=10 right after"
    )]
    let halves = (scaled as i32).clamp(0, 10);
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5 - (halves + 1) / 2;
    "★".repeat(usize::try_from(full).unwrap_or(0))
        + &"✬".repeat(usize::try_from(half).unwrap_or(0))
        + &"☆".repeat(usize::try_from(empty).unwrap_or(0))
}

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());

pub(crate) fn escape_markdown(text: &str) -> String {
    let text = MARKDOWN_INDENT.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, "").into_owned(),
    );
    let inline: String = text
        .chars()
        .flat_map(|character| {
            if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
                vec!['\\', character]
            } else {
                vec![character]
            }
        })
        .collect();
    inline
        .split('\n')
        .map(|line| {
            let escaped = escape_block_start(line);
            let mut out = String::with_capacity(escaped.len());
            let mut rest = escaped.as_str();
            while let Some(index) = rest.find('`') {
                out.push_str(&rest[..=index]);
                let after = &rest[index + 1..];
                if after.contains('`') {
                    out.insert(out.len() - 1, '\\');
                }
                rest = after;
            }
            out.push_str(rest);
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_block_start(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes) && follows_space(&line[hashes..]) {
        return format!("\\{line}");
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '+')
        && follows_space(&line[1..])
    {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    let mut characters = line.chars();
    if let Some(first) = characters.next()
        && matches!(first, '-' | '=' | ':' | '|' | '~')
        && characters.all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(delimiter) = rest.chars().next()
            && matches!(delimiter, '.' | ')')
            && follows_space(&rest[1..])
        {
            return format!("{}\\{rest}", &line[..digits]);
        }
    }
    line.to_owned()
}

fn follows_space(rest: &str) -> bool {
    rest.chars().next().is_none_or(char::is_whitespace)
}

fn parse_date(value: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_drop_redundant_titles() {
        let dto: ChapterDto = serde_json::from_str(
            r#"{"id": 7, "chapter_number": 12, "title": "Bölüm 12", "created_at": "2026-07-17 08:12:07"}"#,
        )
        .unwrap();
        let chapter = dto.to_schapter("35");
        assert_eq!(chapter.name, "Bölüm 12");
        assert_eq!(chapter.url, "7");
        assert_eq!(
            chapter.memo.get("number").and_then(Value::as_str),
            Some("12")
        );
        assert_eq!(chapter.date_upload, 1_784_275_927_000);

        let titled: ChapterDto =
            serde_json::from_str(r#"{"id": 8, "chapter_number": 2.5, "title": " Koleksiyoncu "}"#)
                .unwrap();
        assert_eq!(titled.to_schapter("35").name, "Bölüm 2.5 - Koleksiyoncu");
    }

    #[test]
    fn descriptions_follow_the_markdown_builder() {
        let json = r#"{
            "series": {
                "id": "40",
                "title": "T",
                "rating": 4.5,
                "description": "  Line one\n# heading\n\n  indented *star*  ",
                "alt_names": "First, Second , , Third",
                "genres": ["Fantasy", "Fantasy"],
                "type": "manhua",
                "status": "cancelled"
            },
            "chapters": []
        }"#;
        let dto: SeriesDetailsDto = serde_json::from_str(json).unwrap();
        let manga = dto.series.to_smanga();
        assert_eq!(manga.genre.as_deref(), Some("Manhua, Fantasy"));
        assert_eq!(manga.status, STATUS_CANCELLED);
        assert_eq!(
            manga.description.as_deref(),
            Some(
                "★★★★✬ 4.5\n\nLine one\n\\# heading\n\nindented \\*star\\*\n\n**Alternative Names:**\n- First, Second , , Third"
            )
        );
    }

    #[test]
    fn ratings_format_like_big_decimal() {
        assert_eq!(rating_number(5.0), "5");
        assert_eq!(rating_number(4.5), "4.5");
        assert_eq!(rating_number(4.66), "4.66");
        assert_eq!(rating_stars(5.0, 5), "★★★★★");
        assert_eq!(rating_stars(4.5, 5), "★★★★✬");
        assert_eq!(rating_stars(0.0, 5), "☆☆☆☆☆");
    }
}
