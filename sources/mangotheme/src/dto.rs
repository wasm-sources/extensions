use std::sync::LazyLock;

use chrono::{DateTime, NaiveDate};
use ext_common::api::{SChapter, SManga, SourceError};
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use url::Url;

static MIDNIGHT_OVERFLOW_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d{4}-\d{2}-\d{2})T24:(\d{2}:\d{2}(?:\.\d{1,3})?)(.*)$").ok());

const fn default_none<T>() -> Option<T> {
    None
}

#[derive(Deserialize)]
pub(crate) struct MangoThemeResponse<T> {
    #[serde(
        default = "default_none",
        alias = "dados",
        alias = "obras",
        alias = "obra",
        alias = "data",
        alias = "capitulos",
        alias = "capitulo",
        alias = "formatos",
        alias = "status",
        alias = "tags"
    )]
    pub payload: Option<T>,
    #[serde(default)]
    pub pagination: Option<MangoThemePaginationDto>,
}

impl<T> MangoThemeResponse<T> {
    pub(crate) fn into_items(self) -> Result<T, SourceError> {
        self.payload
            .ok_or_else(|| SourceError::Other("Response payload not found".to_owned()))
    }
}

#[derive(Deserialize)]
pub(crate) struct MangoThemePaginationDto {
    #[serde(default, rename = "hasNextPage")]
    pub has_next_page: bool,
}

#[derive(Deserialize)]
pub(crate) struct MangoThemeMangaDto {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(alias = "nome")]
    pub title: String,
    #[serde(default, alias = "nome_url", alias = "permalink", alias = "url")]
    pub slug: Option<String>,
    #[serde(default, rename = "coverImage", alias = "imagem")]
    pub cover_image: Option<String>,
    #[serde(default, alias = "descricao")]
    pub description: Option<String>,
    #[serde(default, rename = "status_id")]
    pub status_id: Option<i32>,
    #[serde(default, rename = "banner_imagem")]
    pub banner_image: Option<String>,
    #[serde(default, rename = "status_nome")]
    pub status_name: Option<String>,
    #[serde(default)]
    pub tags: Vec<MangoThemeTagDto>,
    #[serde(default, alias = "capitulos")]
    pub chapters: Vec<MangoThemeChapterDto>,
}

impl MangoThemeMangaDto {
    pub(crate) fn to_smanga(
        &self,
        cdn_url: &str,
        fallback_slug: Option<&str>,
    ) -> Result<SManga, SourceError> {
        let manga_id = self
            .id
            .ok_or_else(|| SourceError::Other("Missing manga id".to_owned()))?;
        let slug = self.slug.as_deref().or(fallback_slug);
        let thumbnail_url = self
            .cover_image
            .as_deref()
            .or(self.banner_image.as_deref())
            .and_then(|value| to_absolute_url(value, cdn_url));
        let description = self
            .description
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned);
        let genre = (!self.tags.is_empty()).then(|| {
            self.tags
                .iter()
                .map(|tag| tag.name.trim())
                .collect::<Vec<_>>()
                .join(", ")
        });

        Ok(SManga {
            url: build_internal_manga_url(manga_id, slug),
            title: Some(self.title.clone()),
            thumbnail_url,
            description,
            genre,
            status: parse_status(self.status_name.as_deref(), self.status_id),
            ..SManga::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct MangoThemeTagDto {
    #[serde(alias = "nome")]
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangoThemeChapterDto {
    #[serde(rename = "mangaId", alias = "obra_id")]
    pub manga_id: i64,
    #[serde(
        rename = "number",
        alias = "numero",
        deserialize_with = "deserialize_string_or_number"
    )]
    pub number: String,
    #[serde(default, rename = "createdAt", alias = "criado_em")]
    pub created_at: Option<String>,
    #[serde(default, rename = "updatedAt", alias = "atualizado_em")]
    pub updated_at: Option<String>,
}

impl MangoThemeChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_slug: Option<&str>) -> SChapter {
        let formatted = format_chapter_number(&self.number);
        SChapter {
            url: build_internal_chapter_url(self.manga_id, &formatted, manga_slug),
            name: format!("Capitulo {formatted}"),
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            date_upload: parse_api_date(self.created_at.as_deref().or(self.updated_at.as_deref())),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangoThemePageChapterDto {
    #[serde(default, rename = "pages", alias = "paginas")]
    pub pages: Vec<MangoThemePageDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangoThemePageDto {
    #[serde(rename = "number", alias = "numero")]
    pub number: i32,
    #[serde(
        default,
        rename = "url",
        alias = "cdn_id",
        alias = "imagem",
        alias = "image",
        alias = "src",
        alias = "link",
        alias = "path",
        alias = "arquivo"
    )]
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MangoThemeLoginResponseDto {
    #[serde(default, alias = "access_token")]
    pub token: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct MangoThemeAuthRequestDto<'a> {
    pub email: &'a str,
    #[serde(rename = "senha")]
    pub password: &'a str,
}

fn deserialize_string_or_number<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::String(text) => Ok(text),
        Value::Number(num) => Ok(num.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        other @ (Value::Null | Value::Array(_) | Value::Object(_)) => Ok(other.to_string()),
    }
}

#[must_use]
pub(crate) fn format_chapter_number(raw: &str) -> String {
    raw.parse::<f32>().ok().map_or_else(
        || raw.to_owned(),
        |num| {
            let formatted = num.to_string();
            formatted
                .strip_suffix(".0")
                .unwrap_or(&formatted)
                .to_owned()
        },
    )
}

#[must_use]
pub(crate) fn build_internal_manga_url(manga_id: i64, manga_slug: Option<&str>) -> String {
    let mut url = format!("/obra/{manga_id}");
    if let Some(slug) = manga_slug.and_then(to_stored_slug) {
        url.push_str("?slug=");
        url.push_str(&slug);
    }
    url
}

#[must_use]
pub(crate) fn build_internal_chapter_url(
    manga_id: i64,
    chapter_number: &str,
    manga_slug: Option<&str>,
) -> String {
    let mut url = format!("/obra/{manga_id}/capitulo/{chapter_number}");
    if let Some(slug) = manga_slug.and_then(to_stored_slug) {
        url.push_str("?slug=");
        url.push_str(&slug);
    }
    url
}

#[must_use]
pub(crate) fn to_stored_slug(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let before_query = trimmed.split('?').next().unwrap_or(trimmed);
    let no_trailing = before_query.trim_end_matches('/');
    let segment = no_trailing.rsplit('/').next().unwrap_or(no_trailing);
    (!segment.is_empty()).then(|| segment.to_owned())
}

#[must_use]
pub(crate) fn to_absolute_url(image_url: &str, base_url: &str) -> Option<String> {
    if image_url.trim().is_empty() {
        return None;
    }
    if Url::parse(image_url).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https")) {
        return Some(image_url.to_owned());
    }
    Some(format!("{base_url}/{}", image_url.trim_start_matches('/')))
}

#[must_use]
pub(crate) fn parse_api_date(date_string: Option<&str>) -> i64 {
    let Some(trimmed) = date_string.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    let normalized = normalize_midnight_overflow(trimmed);
    DateTime::parse_from_rfc3339(&normalized).map_or(0, |dt| dt.timestamp_millis())
}

fn normalize_midnight_overflow(value: &str) -> String {
    let Some(captures) = MIDNIGHT_OVERFLOW_RE
        .as_ref()
        .and_then(|re| re.captures(value))
    else {
        return value.to_owned();
    };
    let Some(date_part) = captures.get(1).map(|m| m.as_str()) else {
        return value.to_owned();
    };
    let Some(next_day) = NaiveDate::parse_from_str(date_part, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.succ_opt())
    else {
        return value.to_owned();
    };
    let time_part = captures.get(2).map_or("", |m| m.as_str());
    let suffix = captures.get(3).map_or("", |m| m.as_str());
    format!("{next_day}T00:{time_part}{suffix}")
}

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[must_use]
pub(crate) fn parse_status(status_name: Option<&str>, status_id: Option<i32>) -> i32 {
    match status_name.map(str::trim) {
        Some("Ativo" | "Em Andamento") => STATUS_ONGOING,
        Some("Concluído") => STATUS_COMPLETED,
        Some("Hiato" | "Pausado") => STATUS_ON_HIATUS,
        Some("Cancelado") => STATUS_CANCELLED,
        _ => match status_id {
            Some(1 | 6) => STATUS_ONGOING,
            Some(2 | 5) => STATUS_ON_HIATUS,
            Some(3) => STATUS_COMPLETED,
            Some(4) => STATUS_CANCELLED,
            _ => STATUS_UNKNOWN,
        },
    }
}

#[must_use]
pub(crate) fn extract_manga_id(url: &str) -> &str {
    let after_slash = url.rsplit('/').next().unwrap_or(url);
    let before_query = after_slash.split('?').next().unwrap_or(after_slash);
    let before_hash = before_query.split('#').next().unwrap_or(before_query);
    before_hash.split('-').next().unwrap_or(before_hash)
}

#[must_use]
pub(crate) fn extract_chapter_manga_id(url: &str) -> &str {
    let after_obra = url.split_once("/obra/").map_or(url, |(_, rest)| rest);
    after_obra.split('/').next().unwrap_or(after_obra)
}

#[must_use]
pub(crate) fn extract_chapter_number(url: &str) -> &str {
    let after_slash = url.rsplit('/').next().unwrap_or(url);
    let before_query = after_slash.split('?').next().unwrap_or(after_slash);
    before_query.split('#').next().unwrap_or(before_query)
}

#[must_use]
pub(crate) fn extract_stored_slug(url: &str) -> &str {
    url.split_once("?slug=")
        .map_or("", |(_, rest)| rest.split('&').next().unwrap_or(rest))
}

#[must_use]
pub(crate) fn create_timed_web_url_hash(
    manga_id: &str,
    salt: &str,
    now_ms: i64,
    window_ms: i64,
) -> String {
    let time_window = now_ms / window_ms;
    let payload = format!("{manga_id}-{time_window}-{salt}");
    let mut hash: i32 = 0;
    for unit in payload.encode_utf16() {
        hash = hash
            .wrapping_shl(5)
            .wrapping_sub(hash)
            .wrapping_add(i32::from(unit));
    }
    radix36(i64::from(hash).unsigned_abs())
}

fn radix36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".to_owned();
    }
    let mut buf = Vec::new();
    while value > 0 {
        let rem = usize::try_from(value % 36).unwrap_or(0);
        if let Some(&digit) = DIGITS.get(rem) {
            buf.push(digit);
        }
        value /= 36;
    }
    buf.reverse();
    String::from_utf8(buf).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_chapter_numbers() {
        assert_eq!(format_chapter_number("945"), "945");
        assert_eq!(format_chapter_number("945.0"), "945");
        assert_eq!(format_chapter_number("12.5"), "12.5");
        assert_eq!(format_chapter_number("12.50"), "12.5");
        assert_eq!(format_chapter_number("extra"), "extra");
    }

    #[test]
    fn normalizes_midnight_overflow_dates() {
        assert_eq!(
            parse_api_date(Some("2026-01-31T24:05:10.500Z")),
            parse_api_date(Some("2026-02-01T00:05:10.500Z"))
        );
        assert_eq!(parse_api_date(None), 0);
        assert_eq!(parse_api_date(Some("")), 0);
    }

    #[test]
    fn extracts_ids_and_slugs() {
        assert_eq!(extract_manga_id("/obra/1404?slug=foo"), "1404");
        assert_eq!(extract_manga_id("/obra/zzzz-missing"), "zzzz");
        assert_eq!(
            extract_chapter_manga_id("/obra/1404/capitulo/945?slug=foo"),
            "1404"
        );
        assert_eq!(
            extract_chapter_number("/obra/1404/capitulo/945?slug=foo"),
            "945"
        );
        assert_eq!(
            extract_stored_slug("/obra/1404/capitulo/945?slug=foo&x=1"),
            "foo"
        );
        assert_eq!(extract_stored_slug("/obra/1404"), "");
    }

    #[test]
    fn computes_timed_web_url_hash() {
        assert_eq!(
            create_timed_web_url_hash(
                "1404",
                "mango-secret-salt-2024",
                1_796_549_386_589,
                7_200_000
            ),
            radix36(i64::from(hash_java("1404-249520-mango-secret-salt-2024")).unsigned_abs())
        );
    }

    fn hash_java(input: &str) -> i32 {
        let mut h: i32 = 0;
        for u in input.encode_utf16() {
            h = h.wrapping_mul(31).wrapping_add(i32::from(u));
        }
        h
    }
}
