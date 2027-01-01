use std::collections::HashSet;

use chrono::DateTime;
use ext_common::api::{ChapterThumbnail, ContentAccess, ExtraInfo, SChapter, SManga};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::description::{Markdown, html_text};

const COMIC_TYPES: [&str; 4] = ["MANHWA", "MANHUA", "MANGA", "WEBTOON"];
const LOCKED_ICON: &str = "\u{1F512}";
const UNLOCKED_ICON: &str = "\u{1F513}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiSeries {
    #[serde(default)]
    pub data: Vec<MangaDto>,
    pub meta: Option<Pagination>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pagination {
    #[serde(default)]
    pub has_more: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    pub id: String,
    pub title: String,
    pub cover_image: Option<String>,
    #[serde(default)]
    pub slug: String,
    pub url_slug: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub rating: f64,
    pub rating_count: Option<i64>,
    #[serde(default)]
    pub is_hot: bool,
    #[serde(default)]
    pub is_mature: bool,
    pub sale_percent: Option<i64>,
    pub original_title: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<GenreDto>,
    #[serde(default)]
    pub tags: Vec<GenreDto>,
    pub team: Option<TeamDto>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GenreDto {
    #[serde(default)]
    pub name: String,
    pub genre: Option<GenreSlugDto>,
    pub count: Option<i64>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreSlugDto {
    #[serde(default)]
    pub slug: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct TeamDto {
    pub name: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub number: f64,
    pub title: Option<String>,
    pub published_at: Option<String>,
    #[serde(default)]
    pub is_locked: bool,
    pub coin_price: Option<i64>,
    pub cover_image: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailDto {
    pub series: MangaDto,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
    #[serde(default = "first_page")]
    pub total_pages: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelatedDto {
    #[serde(default)]
    pub similar_series: Vec<MangaDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailDto {
    pub chapter: ChapterPagesDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    #[serde(default)]
    pub pages: Vec<Value>,
}

#[derive(Deserialize)]
pub(crate) struct JsonLdScriptDto {
    #[serde(rename = "__html")]
    pub html: String,
}

#[derive(Deserialize)]
pub(crate) struct JsonLdBookDto {
    pub author: Option<JsonLdPersonDto>,
}

#[derive(Deserialize)]
pub(crate) struct JsonLdPersonDto {
    pub name: Option<String>,
}

fn first_page() -> i64 {
    1
}

fn is_object_with(value: &Value, key: &str) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.contains_key(key))
}

fn is_novel(series: Option<&Value>) -> bool {
    series
        .and_then(Value::as_object)
        .and_then(|series| series.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.to_ascii_uppercase().contains("NOVEL"))
}

#[must_use]
pub(crate) fn detail_predicate(value: &Value) -> bool {
    is_object_with(value, "series")
        && is_object_with(value, "chapters")
        && !is_novel(value.get("series"))
}

#[must_use]
pub(crate) fn related_predicate(value: &Value) -> bool {
    is_object_with(value, "similarSeries")
}

#[must_use]
pub(crate) fn chapter_predicate(value: &Value) -> bool {
    value
        .get("chapter")
        .is_some_and(|chapter| is_object_with(chapter, "pages"))
}

#[must_use]
pub(crate) fn json_ld_predicate(value: &Value) -> bool {
    value
        .get("__html")
        .and_then(Value::as_str)
        .is_some_and(|html| html.contains(r#""@type":"Book""#))
}

fn to_label(raw: &str) -> String {
    raw.to_lowercase()
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn strip_emoji(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii() || c.is_alphabetic())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn status_code(status: &str) -> i32 {
    match status {
        "ONGOING" => 1,
        "COMPLETED" => 2,
        "HIATUS" => 6,
        "DROPPED" | "CANCELLED" | "DISCONTINUED" => 5,
        "UPCOMING" => 8,
        _ => 0,
    }
}

fn origin_language_tag(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "japanese" => Some("ja"),
        "korean" => Some("ko"),
        "chinese" => Some("zh"),
        "english" => Some("en"),
        "french" => Some("fr"),
        "spanish" => Some("es"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        "russian" => Some("ru"),
        "thai" => Some("th"),
        "vietnamese" => Some("vi"),
        "indonesian" => Some("id"),
        "arabic" => Some("ar"),
        "turkish" => Some("tr"),
        "polish" => Some("pl"),
        _ => None,
    }
}

fn memo(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), Value::String((*value).to_owned())))
        .collect()
}

impl GenreDto {
    fn display_name(&self) -> String {
        let name = if self.name.trim().is_empty() {
            self.genre.as_ref().map_or("", |genre| genre.slug.as_str())
        } else {
            self.name.as_str()
        };
        let name = strip_emoji(name);
        match self.count {
            Some(count) => format!("{name} ({count})"),
            None => name,
        }
    }
}

impl MangaDto {
    #[must_use]
    pub(crate) fn is_comic(&self) -> bool {
        COMIC_TYPES.contains(&self.kind.as_str())
    }

    #[must_use]
    pub(crate) fn to_smanga(
        &self,
        base: &Url,
        memo_slug: Option<&str>,
        fallback_slug: &str,
        author: Option<String>,
    ) -> SManga {
        let slug = [
            self.url_slug.as_deref().unwrap_or(""),
            memo_slug.unwrap_or(""),
            fallback_slug,
        ]
        .into_iter()
        .find(|candidate| !candidate.trim().is_empty())
        .unwrap_or(self.slug.as_str());
        let original_language = origin_language_tag(&self.origin)
            .or_else(|| comic_type_language(&self.kind))
            .map(str::to_owned);
        let title_trimmed = self.title.trim();
        let mut alt_titles = Vec::new();
        for alias in self.original_title.iter().chain(self.aliases.iter()) {
            let trimmed = alias.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !alt_titles
                    .iter()
                    .any(|existing: &String| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
        let rating = (self.rating > 0.0)
            .then(|| {
                rating_from_scale(
                    self.rating,
                    10.0,
                    self.rating_count.and_then(|v| i32::try_from(v).ok()),
                )
            })
            .flatten();
        let mut extra_info = Vec::new();
        let type_label = to_label(&self.kind);
        if !type_label.trim().is_empty() {
            extra_info.push(ExtraInfo {
                label: "Type".to_owned(),
                value: type_label.trim().to_owned(),
            });
        }
        let origin_label = to_label(&self.origin);
        if !origin_label.trim().is_empty() {
            extra_info.push(ExtraInfo {
                label: "Origin".to_owned(),
                value: origin_label.trim().to_owned(),
            });
        }
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_image
                .as_deref()
                .and_then(|cover| base.join(cover).ok())
                .map(|url| url.to_string()),
            author,
            description: self.description_markdown(),
            genre: self.genre_text(),
            original_language,
            alt_titles,
            rating,
            extra_info,
            status: status_code(&self.status),
            memo: memo(&[("id", self.id.as_str()), ("slug", slug)]),
            ..SManga::default()
        }
    }

    fn genre_text(&self) -> Option<String> {
        let mut genres = Vec::new();
        if !self.kind.trim().is_empty() {
            genres.push(to_label(&self.kind));
        }
        if !self.origin.trim().is_empty() {
            genres.push(to_label(&self.origin));
        }
        if self.is_mature {
            genres.push("Mature".to_owned());
        }
        genres.extend(self.genres.iter().map(GenreDto::display_name));
        genres.extend(self.tags.iter().map(GenreDto::display_name));
        let mut seen = HashSet::new();
        genres.retain(|genre| seen.insert(genre.clone()));
        if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        }
    }

    fn description_markdown(&self) -> Option<String> {
        let mut md = Markdown::default();
        md.rating(
            (self.rating > 0.0).then_some(self.rating / 2.0),
            self.rating_count,
        );
        let mut info = Vec::new();
        if self.is_hot {
            info.push("Featured".to_owned());
        }
        if self.is_mature {
            info.push("Mature".to_owned());
        }
        if let Some(sale) = self.sale_percent.filter(|sale| *sale > 0) {
            info.push(format!("Sale: {sale}%"));
        }
        for text in &info {
            md.info(text);
        }
        md.field("Type", &to_label(&self.kind));
        md.field("Origin", &to_label(&self.origin));
        md.separator();
        if let Some(description) = &self.description {
            md.description(&html_text(description));
        }
        let title = self.title.to_lowercase();
        let aliases: Vec<String> = self
            .original_title
            .iter()
            .chain(self.aliases.iter())
            .filter(|alias| alias.trim().to_lowercase() != title)
            .cloned()
            .collect();
        md.alt_titles(&aliases);
        md.build()
    }
}

impl ChapterDto {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32"
    )]
    #[must_use]
    pub(crate) fn chapter_number(&self) -> f32 {
        self.number as f32
    }

    #[must_use]
    pub(crate) fn to_schapter(
        &self,
        manga_slug: &str,
        team: Option<&str>,
        base_url: &str,
    ) -> SChapter {
        let number = self.number.to_string();
        let title = match self.title.as_deref() {
            Some(title) if !title.trim().is_empty() && title != number => title.to_owned(),
            _ => format!("Chapter {number}"),
        };
        let coin_price = self.coin_price.unwrap_or_else(|| i64::from(self.is_locked));
        let content_access = if self.is_locked {
            ContentAccess::Locked
        } else if coin_price != 0 {
            ContentAccess::Unlocked
        } else {
            ContentAccess::Open
        };
        let name = if self.is_locked {
            format!("{LOCKED_ICON} {title}")
        } else if coin_price != 0 {
            format!("{UNLOCKED_ICON} {title}")
        } else {
            title
        };
        let memo = [
            ("id".to_owned(), Value::String(self.id.clone())),
            ("slug".to_owned(), Value::String(manga_slug.to_owned())),
            ("number".to_owned(), Value::String(number)),
            ("isLocked".to_owned(), Value::Bool(self.is_locked)),
        ]
        .into_iter()
        .collect();
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number: self.chapter_number(),
            number: Some(chapter_number_string(self.number)),
            content_access,
            scanlator: team.map(str::to_owned),
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map_or(0, |date| date.timestamp_millis()),
            memo,
            thumbnail: self
                .cover_image
                .as_deref()
                .filter(|u| !u.is_empty())
                .and_then(|u| {
                    let mut parsed = url::Url::parse(base_url).ok()?;
                    parsed.set_path("/_next/image");
                    parsed
                        .query_pairs_mut()
                        .clear()
                        .append_pair("url", u)
                        .append_pair("w", "256")
                        .append_pair("q", "75");
                    ChapterThumbnail::clamped(parsed.to_string(), 5.0 / 7.0)
                }),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_status_follow_the_site_values() {
        assert_eq!(to_label("MANHWA"), "Manhwa");
        assert_eq!(to_label("SLICE_OF_LIFE"), "Slice Of Life");
        assert_eq!(status_code("COMPLETED"), 2);
        assert_eq!(status_code("HIATUS"), 6);
        assert_eq!(status_code("UNKNOWN"), 0);
        assert_eq!(strip_emoji("🔥 Action™ 2"), "Action 2");
    }

    #[test]
    fn locked_chapters_get_a_lock_icon() {
        let chapter = ChapterDto {
            id: "c1".to_owned(),
            number: 15.0,
            title: None,
            published_at: None,
            is_locked: true,
            coin_price: None,
            cover_image: None,
        };
        let converted = chapter.to_schapter("slug", None, "https://example.com");
        assert_eq!(converted.name, format!("{LOCKED_ICON} Chapter 15"));
        assert_eq!(converted.chapter_number, 15.0);
        assert_eq!(
            converted.memo.get("number"),
            Some(&Value::String("15".to_owned()))
        );
    }
}
