use std::fmt::Write as _;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

#[must_use]
pub(crate) fn http_url(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct BrowseDto {
    pub results: Vec<BrowseMangaDto>,
    #[serde(rename = "totalCount")]
    pub total_count: i32,
    pub page: i32,
}

#[derive(Deserialize)]
pub(crate) struct BrowseMangaDto {
    title: String,
    slug: String,
    #[serde(default, rename = "cover_image")]
    cover_image: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenresDto {
    #[serde(rename = "allGenres")]
    pub all_genres: Vec<GenreDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub slug: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangaPageDto {
    pub manga: MangaDto,
    pub chapters: Vec<ChapterDto>,
    #[serde(default, rename = "jsonLd")]
    pub json_ld: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct LdJsonDto {
    #[serde(rename = "@graph", default)]
    pub graph: Option<Vec<LdNodeDto>>,
}

#[derive(Deserialize)]
pub(crate) struct LdNodeDto {
    #[serde(rename = "@type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    title: String,
    pub slug: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default, rename = "cover_image")]
    cover_image: Option<String>,
    #[serde(default)]
    genres: Option<Vec<GenreDto>>,
    #[serde(default, rename = "alternative_titles")]
    alternative_titles: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "chapter_number")]
    chapter_number: f64,
    title: String,
    #[serde(default)]
    group: Option<String>,
    #[serde(default, rename = "created_at")]
    created_at: Option<String>,
    #[serde(default, rename = "release_date")]
    release_date: Option<String>,
}

impl BrowseMangaDto {
    pub(crate) fn to_smanga(&self, base: &url::Url) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self
                .cover_image
                .as_ref()
                .and_then(|cover| base.join(cover).ok())
                .map(Into::into),
            ..SManga::default()
        }
    }
}

impl MangaDto {
    pub(crate) fn to_smanga(&self, base: &url::Url, synopsis: Option<&str>) -> SManga {
        let mut genre: Vec<String> = Vec::new();
        if let Some(kind) = self.kind.as_deref() {
            genre.push(upper_first(kind));
        }
        for genre_item in self.genres.as_deref().unwrap_or_default() {
            if !genre.contains(&genre_item.name) {
                genre.push(genre_item.name.clone());
            }
        }
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self
                .cover_image
                .as_ref()
                .and_then(|cover| base.join(cover).ok())
                .map(Into::into),
            description: build_description(synopsis, self.alternative_titles.as_deref()),
            genre: (!genre.is_empty()).then(|| genre.join(", ")),
            author: self.author.clone(),
            artist: self.artist.clone(),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let number = self.chapter_number.to_string();
        let number = number.strip_suffix(".0").unwrap_or(&number);
        let mut url = format!("/title/{manga_slug}/chapter/{number}");
        if let Some(group) = self.group.as_deref() {
            url.push_str("?group=");
            url.push_str(&encode_component(group));
        }
        SChapter {
            url,
            name: self.title.clone(),
            chapter_number: -1.0,
            scanlator: self.group.clone().filter(|group| group != "(none)"),
            date_upload: self
                .release_date
                .as_deref()
                .or(self.created_at.as_deref())
                .map_or(0, parse_instant),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn upper_first(value: &str) -> String {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return String::new();
    };
    first.to_uppercase().collect::<String>() + characters.as_str()
}

fn build_description(synopsis: Option<&str>, alternative: Option<&[String]>) -> Option<String> {
    let mut out = String::new();
    if let Some(text) = synopsis {
        out.push_str(text.trim());
    }
    if let Some(titles) = alternative.filter(|titles| !titles.is_empty()) {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("Alternative titles:\n");
        for title in titles {
            out.push_str("- ");
            out.push_str(title.trim());
            out.push('\n');
        }
    }
    let trimmed = out.trim().to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled" | "dropped") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_instant(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~') {
            out.push(character);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> url::Url {
        url::Url::parse("https://komix.to").unwrap()
    }

    #[test]
    fn browse_entries_resolve_covers_against_the_base() {
        let dto: BrowseMangaDto = serde_json::from_str(
            r#"{"title":"  Keep the Likes Private ","slug":"keep-the-likes-private","cover_image":"/api/images?path=keep-the-likes-private%2Fcover.jpg"}"#,
        )
        .unwrap();
        let manga = dto.to_smanga(&base());
        assert_eq!(manga.url, "keep-the-likes-private");
        assert_eq!(manga.title.as_deref(), Some("Keep the Likes Private"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://komix.to/api/images?path=keep-the-likes-private%2Fcover.jpg")
        );
    }

    #[test]
    fn details_build_genres_and_descriptions() {
        let dto: MangaDto = serde_json::from_str(
            r#"{"title":"T","slug":"t","status":"dropped","type":"manhwa",
                "genres":[{"slug":"romance","name":"Romance"},{"slug":"romance","name":"Romance"},
                          {"slug":"mature","name":"Mature"}],
                "alternative_titles":["Alt One","Alt Two"]}"#,
        )
        .unwrap();
        let manga = dto.to_smanga(&base(), Some("  A synopsis.  "));
        assert_eq!(manga.genre.as_deref(), Some("Manhwa, Romance, Mature"));
        assert_eq!(manga.status, STATUS_CANCELLED);
        assert_eq!(
            manga.description.as_deref(),
            Some("A synopsis.\n\nAlternative titles:\n- Alt One\n- Alt Two")
        );
    }

    #[test]
    fn chapters_keep_group_scanlators_and_dates() {
        let dto: ChapterDto = serde_json::from_str(
            r#"{"chapter_number":3,"title":"Chapter 3","group":"Athrea Scan",
                "created_at":"2026-01-01T00:00:00.000Z","release_date":"2025-12-31T00:00:00.000Z"}"#,
        )
        .unwrap();
        let chapter = dto.to_schapter("slug");
        assert_eq!(chapter.url, "/title/slug/chapter/3?group=Athrea%20Scan");
        assert_eq!(chapter.scanlator.as_deref(), Some("Athrea Scan"));
        assert_eq!(chapter.date_upload, 1_767_139_200_000);

        let none: ChapterDto = serde_json::from_str(
            r#"{"chapter_number":3.5,"title":"Chapter 3.5","group":"(none)","created_at":"2026-01-01T00:00:00.000Z"}"#,
        )
        .unwrap();
        let chapter = none.to_schapter("slug");
        assert_eq!(chapter.url, "/title/slug/chapter/3.5?group=%28none%29");
        assert_eq!(chapter.scanlator, None);
    }
}
