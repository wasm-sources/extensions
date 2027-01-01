use chrono::DateTime;
use ext_common::api::{ChapterThumbnail, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::{MarkdownDescription, escape_markdown, html_to_markdown};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::BASE_URL;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesListDto {
    pub items: Vec<SeriesDto>,
    pub pagination: PaginationDto,
}

#[derive(Deserialize)]
pub(crate) struct PaginationDto {
    pub page: i64,
    pub pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetailsDto {
    pub item: SeriesDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    pub slug: String,
    pub title: String,
    pub alternative_titles: Vec<String>,
    pub description: String,
    pub cover_url: String,
    pub status: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub rating: Option<RatingDto>,
    pub genres: Vec<NameDto>,
    pub tags: Vec<NameDto>,
    pub authors: Vec<NameDto>,
    pub artists: Vec<NameDto>,
    #[serde(default)]
    pub team_assignments: Vec<TeamAssignmentDto>,
}

#[derive(Deserialize)]
pub(crate) struct RatingDto {
    pub average: Option<f64>,
    pub count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TeamAssignmentDto {
    pub role: String,
    pub user: TeamUserDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TeamUserDto {
    pub display_name: String,
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterListDto {
    pub items: Vec<ChapterDto>,
    pub has_more: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub display_number: String,
    pub number: f64,
    pub title: Option<String>,
    pub extended_title: Option<String>,
    pub volume: Option<NameDto>,
    pub thumbnail_url: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    pub images: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct SelectDto {
    pub children: Vec<Value>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct OptionDto {
    pub value: String,
    #[serde(rename = "children")]
    pub name: String,
}

impl SeriesDto {
    pub(crate) fn is_novel(&self) -> bool {
        self.kind == "novel"
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        let mut genres = vec![capitalize(&self.kind)];
        genres.extend(self.genres.iter().map(|genre| genre.name.clone()));
        genres.extend(self.tags.iter().map(|tag| tag.name.clone()));
        SManga {
            url: format!("/manga/{}/", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover_url.clone()),
            author: non_empty(names_joined(&self.authors)),
            artist: non_empty(names_joined(&self.artists)),
            description: self.build_description(),
            alt_titles: self.alternative_titles.clone(),
            rating: self.rating.as_ref().and_then(|r| {
                ext_common::metadata::rating_from_scale(r.average?, 10., r.count.try_into().ok())
            }),
            extra_info: [
                ("Çevirmen", self.team_names("TRANSLATOR")),
                ("Editör", self.team_names("EDITOR")),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value: value.filter(|v| !v.trim().is_empty())?,
                })
            })
            .collect(),
            genre: non_empty(genres.join(", ")),
            genres,
            status: status_code(&self.status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn build_description(&self) -> Option<String> {
        let rating = self.rating.as_ref().and_then(rating_line);
        let description = Some(strip_invisible(&self.description))
            .map(|html| html_to_markdown(&html, BASE_URL, true))
            .filter(|text| !text.trim().is_empty());
        let fields = self.team_fields();
        let mut alternatives = MarkdownDescription::default();
        alternatives.alt_titles(&self.alternative_titles, "Alternatif İsimler");
        let mut sections = Vec::new();
        let mut fields_placed = false;
        if let Some(rating) = rating {
            match (&description, &fields) {
                (None, Some(fields)) => {
                    sections.push(format!("{rating}\n{fields}"));
                    fields_placed = true;
                }
                _ => sections.push(rating),
            }
        }
        sections.extend(description);
        if !fields_placed {
            sections.extend(fields);
        }
        sections.extend(alternatives.build());
        (!sections.is_empty()).then(|| sections.join("\n\n"))
    }

    fn team_fields(&self) -> Option<String> {
        let fields: Vec<String> = [("Çevirmen", "TRANSLATOR"), ("Editör", "EDITOR")]
            .into_iter()
            .filter_map(|(label, role)| {
                let names = self.team_names(role)?;
                Some(format!(
                    "**{}:** {}",
                    escape_markdown(label),
                    escape_markdown(&names)
                ))
            })
            .collect();
        (!fields.is_empty()).then(|| fields.join(" · "))
    }

    fn team_names(&self, role: &str) -> Option<String> {
        let names: Vec<&str> = self
            .team_assignments
            .iter()
            .filter(|assignment| assignment.role == role)
            .map(|assignment| assignment.user.display_name.as_str())
            .collect();
        non_empty(names.join(", "))
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, series_slug: &str) -> SChapter {
        let subtitle = self
            .extended_title
            .as_deref()
            .filter(|title| !title.is_empty())
            .or(self.title.as_deref())
            .filter(|title| *title != self.display_number);
        let name: Vec<&str> = std::iter::once(self.display_number.as_str())
            .chain(subtitle)
            .collect();
        SChapter {
            url: format!("/series/{series_slug}/chapter/id-{}", self.id),
            name: name.join(" — "),
            number: Some(self.number.to_string()),
            scanlators: self.volume.iter().map(|v| v.name.clone()).collect(),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter_number field requires f32 alongside the full precision number"
            )]
            chapter_number: self.number as f32,
            scanlator: self.volume.as_ref().map(|volume| volume.name.clone()),
            date_upload: self
                .published_at
                .as_deref()
                .and_then(parse_millis)
                .unwrap_or_default(),
            memo: Map::new(),
            thumbnail: self
                .thumbnail_url
                .as_deref()
                .and_then(|url| ChapterThumbnail::clamped(url, 1.0)),
            ..Default::default()
        }
    }
}

pub(crate) fn select_options(children: &[Value]) -> Result<Vec<OptionDto>, SourceError> {
    if children.get(1).and_then(Value::as_str) == Some("option") {
        let props = children
            .get(3)
            .ok_or_else(|| SourceError::Other("genre option without props".to_owned()))?;
        let option: OptionDto = serde_json::from_value(props.clone())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        return Ok(vec![option]);
    }
    let mut options = Vec::new();
    for child in children {
        if let Some(items) = child.as_array() {
            options.extend(select_options(items)?);
        }
    }
    Ok(options)
}

fn names_joined(names: &[NameDto]) -> String {
    names
        .iter()
        .map(|name| name.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn strip_invisible(text: &str) -> String {
    text.chars()
        .filter(|character| !matches!(character, '\u{200B}' | '\u{AD}'))
        .collect()
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn status_code(status: &str) -> i32 {
    match status {
        "ongoing" => STATUS_ONGOING,
        "completed" => STATUS_COMPLETED,
        "hiatus" => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_millis(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn rating_line(rating: &RatingDto) -> Option<String> {
    let average = rating.average.filter(|value| value.is_finite())?;
    Some(format!(
        "{} {} ({})",
        rating_stars(average),
        rating_number(average),
        rating.count
    ))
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

fn rating_stars(rating: f64) -> String {
    let scaled = (rating - 0.5).ceil();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is clamped to 0..=10 right after"
    )]
    let halves = (scaled as i32).clamp(0, 10);
    let full = usize::try_from(halves / 2).unwrap_or(0);
    let half = usize::try_from(halves % 2).unwrap_or(0);
    let empty = usize::try_from(5 - (halves + 1) / 2).unwrap_or(0);
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_stars_follow_half_steps() {
        assert_eq!(rating_stars(9.5), "★★★★✬");
        assert_eq!(rating_stars(10.0), "★★★★★");
        assert_eq!(rating_stars(0.0), "☆☆☆☆☆");
    }

    #[test]
    fn rating_number_trims_trailing_zeros() {
        assert_eq!(rating_number(9.5), "9.5");
        assert_eq!(rating_number(9.45), "9.45");
        assert_eq!(rating_number(10.0), "10");
    }

    #[test]
    fn publish_dates_parse_to_millis() {
        assert_eq!(
            parse_millis("2026-05-21T16:43:48.000Z"),
            Some(1_779_381_828_000)
        );
        assert_eq!(parse_millis("not a date"), None);
    }
}
