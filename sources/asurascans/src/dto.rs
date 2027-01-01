use std::fmt::Write as _;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::html::fragment_text;

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    #[serde(default)]
    pub data: Option<T>,
    #[serde(default)]
    pub meta: Option<MetaDto>,
}

#[derive(Deserialize)]
pub(crate) struct MetaDto {
    #[serde(rename = "has_more", default)]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(rename = "public_url")]
    public_url: String,
    slug: String,
    title: String,
    #[serde(alias = "coverUrl")]
    cover: String,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: format!("/series/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.clone()),
            memo: memo([(
                "slug",
                json!(last_segment(&format!("{base_url}{}", self.public_url))),
            )]),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsDto {
    title: String,
    #[serde(rename = "coverUrl")]
    cover_url: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    rating: Option<f64>,
    #[serde(rename = "bookmarkCount", default)]
    bookmark_count: Option<i64>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(rename = "popularityRank", default)]
    popularity_rank: Option<i64>,
    #[serde(rename = "alternativeTitles", default)]
    alternative_titles: Option<String>,
    #[serde(default)]
    genres: Option<Vec<GenreDto>>,
    #[serde(default)]
    status: Option<String>,
}

impl MangaDetailsDto {
    #[must_use]
    pub(crate) fn to_smanga_details(&self) -> SManga {
        let genres: Vec<String> = self
            .kind
            .as_ref()
            .map(|kind| uppercase_first(kind))
            .into_iter()
            .chain(self.genres.as_ref().map_or_else(Vec::new, |genres| {
                genres
                    .iter()
                    .map(|genre| genre.name.clone())
                    .collect::<Vec<String>>()
            }))
            .collect();
        SManga {
            url: String::new(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover_url.clone()),
            artist: self.artist.clone(),
            author: self.author.clone(),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self
                .alternative_titles
                .iter()
                .flat_map(|t| t.split(if t.contains('•') { '•' } else { ',' }))
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .collect(),
            rating: self
                .rating
                .and_then(|v| ext_common::metadata::rating_from_scale(v, 10.0, None)),
            stats: ext_common::api::MangaStats {
                followers: self.bookmark_count,
                ..Default::default()
            },
            extra_info: self
                .popularity_rank
                .map(|n| ext_common::api::ExtraInfo {
                    label: "Rank".to_owned(),
                    value: format!("#{n}"),
                })
                .into_iter()
                .collect(),
            description: Some(self.parse_description()),
            genre: Some(genres.join(", ")),
            genres,
            status: self.parse_status(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn parse_description(&self) -> String {
        let metadata: Vec<String> = [
            self.popularity_rank.map(|rank| format!("Rank: #{rank}")),
            self.rating
                .map(|rating| format!("Rating: {}", fixed(rating, 2))),
            self.bookmark_count
                .map(|count| format!("Bookmarks: {}", bookmark_count(count))),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut description = String::new();
        if !metadata.is_empty() {
            description.push_str(&metadata.join(" • "));
        }
        if let Some(text) = self
            .description
            .as_ref()
            .map(|html| fragment_text(html))
            .filter(|text| !text.is_empty())
        {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str(&text);
        }
        let alternative = self.alternative_titles.as_ref().map(|titles| {
            titles
                .split(if titles.contains('•') { '•' } else { ',' })
                .map(|title| title.trim().to_owned())
                .filter(|title| !title.is_empty())
                .collect::<Vec<_>>()
        });
        if let Some(alternatives) = alternative.filter(|titles| !titles.is_empty()) {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Alternative Titles:\n");
            description.push_str(
                &alternatives
                    .iter()
                    .map(|title| format!("- {title}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        description
    }

    fn parse_status(&self) -> i32 {
        match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("dropped") => 7,
            Some("axed") => 5,
            _ => 0,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangaUrlDto {
    #[serde(rename = "publicUrl")]
    pub public_url: String,
    #[serde(rename = "seriesSlug")]
    pub series_slug: String,
}

impl MangaUrlDto {
    pub(crate) fn apply(&self, manga: &mut SManga, base_url: &str) {
        manga.url = format!("/series/{}", self.series_slug);
        manga.memo = memo([(
            "slug",
            json!(last_segment(&format!("{base_url}{}", self.public_url))),
        )]);
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    #[serde(default)]
    pub chapters: Option<Vec<ChapterDto>>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    number: f32,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "created_at", default)]
    created_at: String,
    #[serde(rename = "is_premium", alias = "is_locked", default)]
    is_premium: bool,
    #[serde(rename = "early_access_until", default)]
    early_access_until: Option<String>,
    #[serde(rename = "series_slug", default)]
    series_slug: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn is_locked(&self, now_ms: i64) -> bool {
        if self.is_premium {
            return true;
        }
        self.early_access_until
            .as_deref()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .is_some_and(|until| until.timestamp_millis() > now_ms)
    }

    #[must_use]
    pub(crate) fn to_schapter(&self, random_manga_slug: &str, now_ms: i64) -> SChapter {
        let number = number_str(self.number);
        let mut name = String::new();
        if self.is_locked(now_ms) {
            name.push_str("\u{1f512} ");
        }
        let _formatted = write!(name, "Chapter {number}");
        if let Some(title) = self.title.as_ref() {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!(
                "/series/{}/chapter/{number}",
                self.series_slug.as_deref().unwrap_or("null")
            ),
            name,
            number: Some(self.number.to_string()),
            content_access: if self.is_locked(now_ms) {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: -1.0,
            scanlator: None,
            date_upload: chrono::DateTime::parse_from_rfc3339(&self.created_at)
                .map_or(0, |date| date.timestamp_millis()),
            memo: memo([("mangaSlug", json!(random_manga_slug))]),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PageListDto {
    #[serde(default)]
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub url: String,
    #[serde(default)]
    pub tiles: Option<Vec<i32>>,
    #[serde(rename = "tile_cols", default)]
    pub tile_cols: Option<i32>,
    #[serde(rename = "tile_rows", default)]
    pub tile_rows: Option<i32>,
}

fn memo<const N: usize>(pairs: [(&str, Value); N]) -> Map<String, Value> {
    pairs
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn last_segment(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| {
            parsed
                .path_segments()
                .and_then(|mut segments| segments.next_back().map(str::to_owned))
        })
        .unwrap_or_default()
}

fn uppercase_first(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the fraction is checked to be zero before the cast"
)]
fn number_str(number: f32) -> String {
    if number.fract() == 0.0 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}

fn fixed(value: f64, precision: usize) -> String {
    format!("{value:.precision$}").replace('.', ",")
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "the site's bookmark count is small enough for an exact f64"
)]
fn bookmark_count(count: i64) -> String {
    if count >= 1_000_000 {
        format!("{}M", fixed(count as f64 / 1_000_000.0, 1))
    } else if count >= 1_000 {
        format!("{}K", fixed(count as f64 / 1_000.0, 1))
    } else {
        count.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_strings_drop_the_fraction() {
        assert_eq!(number_str(103.0), "103");
        assert_eq!(number_str(103.5), "103.5");
    }

    #[test]
    fn decimal_formatting_uses_the_recorded_separator() {
        assert_eq!(fixed(9.591_412_742_382_271, 2), "9,59");
        assert_eq!(bookmark_count(92_786), "92,8K");
        assert_eq!(bookmark_count(1_500_000), "1,5M");
        assert_eq!(bookmark_count(999), "999");
    }

    #[test]
    fn details_description_matches_the_recorded_layout() {
        let details: MangaDetailsDto = serde_json::from_value(serde_json::json!({
            "title": "T",
            "coverUrl": "c",
            "description": "<p>Hello</p>",
            "rating": 9.5,
            "bookmarkCount": 1234,
            "popularityRank": 1,
            "alternativeTitles": "A • B",
            "type": "manhwa",
            "genres": [{"name": "Action", "slug": "action"}],
            "status": "ongoing"
        }))
        .expect("details");
        let manga = details.to_smanga_details();
        assert_eq!(
            manga.description.as_deref(),
            Some(
                "Rank: #1 • Rating: 9,50 • Bookmarks: 1,2K\n\nHello\n\nAlternative Titles:\n- A\n- B"
            )
        );
        assert_eq!(manga.genre.as_deref(), Some("Manhwa, Action"));
        assert_eq!(manga.status, 1);
    }

    #[test]
    fn chapters_respect_early_access() {
        let chapter: ChapterDto = serde_json::from_value(serde_json::json!({
            "number": 5.0,
            "title": null,
            "created_at": "2026-01-01T00:00:00Z",
            "is_premium": false,
            "early_access_until": "2030-01-01T00:00:00Z",
            "series_slug": "slug"
        }))
        .expect("chapter");
        let parsed = chapter.to_schapter("random", 0);
        assert_eq!(parsed.url, "/series/slug/chapter/5");
        assert_eq!(parsed.name, "\u{1f512} Chapter 5");
        assert!(chapter.is_locked(0));
    }
}
