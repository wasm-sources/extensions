use chrono::{NaiveDate, TimeZone};
use chrono_tz::Europe::Istanbul;
use ext_common::api::{SChapter, SManga};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::Deserialize;

use crate::markdown::escape_markdown;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Catalog {
    pub all_series: Vec<CatalogSeries>,
    pub genres: Vec<Genre>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogSeries {
    pub slug: String,
    pub title: String,
    cover_url: Option<String>,
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub rating: Option<f64>,
}

impl CatalogSeries {
    pub(crate) fn into_manga(self) -> SManga {
        manga(&self.slug, self.title, self.cover_url)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PopularSeries {
    slug: String,
    title: String,
    cover_url: Option<String>,
    pub view_count: i64,
}

impl PopularSeries {
    pub(crate) fn into_manga(self) -> SManga {
        manga(&self.slug, self.title, self.cover_url)
    }
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub name: String,
    pub slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Series {
    slug: String,
    title: String,
    cover_url: Option<String>,
    rating: Option<f64>,
    chapters: Vec<Chapter>,
    alt_title: Option<String>,
    description: Option<String>,
    genres: Vec<Genre>,
}

impl Series {
    pub(crate) fn into_parts(self, author: Option<String>, status: i32) -> (SManga, Vec<SChapter>) {
        let chapters = self
            .chapters
            .into_iter()
            .map(|chapter| chapter.into_chapter(&self.slug))
            .collect();
        let genres = self
            .genres
            .into_iter()
            .map(|genre| genre.name)
            .collect::<Vec<_>>();
        let details = SManga {
            author,
            status,
            alt_titles: self.alt_title.iter().cloned().collect(),
            rating: self
                .rating
                .and_then(|v| ext_common::metadata::rating_from_scale(v, 10., None)),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            genres,
            description: description(
                self.rating,
                self.description.as_deref(),
                self.alt_title.as_deref(),
            ),
            initialized: true,
            ..manga(&self.slug, self.title, self.cover_url)
        };
        (details, chapters)
    }
}

fn manga(slug: &str, title: String, cover_url: Option<String>) -> SManga {
    SManga {
        url: format!("/manga/{slug}"),
        title: Some(title),
        thumbnail_url: cover_url,
        ..SManga::default()
    }
}

fn description(
    rating: Option<f64>,
    summary: Option<&str>,
    alt_title: Option<&str>,
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(rating) = rating.filter(|rating| rating.is_finite()) {
        sections.push(rating_text(rating));
    }
    if let Some(summary) = summary.map(str::trim).filter(|summary| !summary.is_empty()) {
        sections.push(escape_markdown(summary));
    }
    if let Some(alt_title) = alt_title.map(str::trim).filter(|title| !title.is_empty()) {
        sections.push(format!(
            "**Alternative Names:**\n- {}",
            escape_markdown(alt_title)
        ));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the half-star count is clamped to 0 through 10"
)]
fn rating_text(rating: f64) -> String {
    let halves = (rating - 0.5).ceil().clamp(0.0, 10.0) as usize;
    let number = rating.to_string();
    let rounded = number.parse::<Decimal>().map_or(number, |value| {
        value
            .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
            .normalize()
            .to_string()
    });
    format!(
        "{}{}{} {rounded}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    slug: String,
    title: String,
    time_ago: Option<String>,
}

impl Chapter {
    fn into_chapter(self, series_slug: &str) -> SChapter {
        SChapter {
            url: format!("/manga/{series_slug}/{}", self.slug),
            name: self.title,
            date_upload: self.time_ago.as_deref().map_or(0, chapter_date),
            chapter_number: -1.0,
            ..SChapter::default()
        }
    }
}

fn chapter_date(raw: &str) -> i64 {
    let Some((day, month, year)) = raw.split_once('.').and_then(|(day, rest)| {
        let (month, year) = rest.split_once('.')?;
        if day.len() != 2
            || month.len() != 2
            || year.len() != 4
            || !raw.bytes().all(|c| c == b'.' || c.is_ascii_digit())
        {
            return None;
        }
        Some((
            day.parse::<u32>().ok()?,
            month.parse::<u32>().ok()?,
            year.parse::<i32>().ok()?,
        ))
    }) else {
        return 0;
    };
    if !(1..=31).contains(&day) || year == 0 {
        return 0;
    }
    (1..=day)
        .rev()
        .find_map(|date| NaiveDate::from_ymd_opt(year, month, date))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Istanbul.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

#[derive(Deserialize)]
pub(crate) struct ChapterPages {
    pub pages: Vec<Image>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Image {
    pub page_number: i32,
    pub image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct JsonLdScript {
    #[serde(rename = "__html")]
    html: String,
}

impl JsonLdScript {
    pub(crate) fn author(&self) -> Result<Option<String>, serde_json::Error> {
        let json: JsonLd = serde_json::from_str(&self.html)?;
        Ok(json
            .graph
            .into_iter()
            .find_map(|node| node.author.map(|author| author.name)))
    }
}

#[derive(Deserialize)]
struct JsonLd {
    #[serde(rename = "@graph")]
    graph: Vec<JsonLdNode>,
}

#[derive(Deserialize)]
struct JsonLdNode {
    author: Option<JsonLdAuthor>,
}

#[derive(Deserialize)]
struct JsonLdAuthor {
    name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_use_istanbul_midnight_and_smart_month_ends() {
        assert_eq!(chapter_date("01.01.2020"), 1_577_826_000_000);
        assert_eq!(chapter_date("31.02.2020"), chapter_date("29.02.2020"));
        assert_eq!(chapter_date("32.02.2020"), 0);
        assert_eq!(chapter_date("1.01.2020"), 0);
    }
}
