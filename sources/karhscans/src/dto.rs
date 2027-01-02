use chrono::DateTime;
use ext_common::api::{ChapterStats, SChapter, SManga};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub(crate) data: T,
}

#[derive(Deserialize)]
pub(crate) struct ListDto<T> {
    pub(crate) data: Vec<T>,
    pub(crate) pagination: PaginationDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PaginationDto {
    pub(crate) has_next: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    id: String,
    title: String,
    public_slug: String,
    description: Option<String>,
    cover_image: Option<String>,
    release_status: Option<String>,
    #[serde(default, deserialize_with = "de_opt_f64")]
    average_rating: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_i32")]
    rating_count: Option<i32>,
    #[serde(default)]
    categories: Vec<CategoryDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CategoryDto {
    name: String,
    name_en: String,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self, base_url: &str, lang: &str) -> SManga {
        let mut md = MarkdownDescription::default();
        if let Some(desc) = self.description.as_deref() {
            md.description_text(desc);
        }
        let status = match self.release_status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("cancelled") => 5,
            _ => 0,
        };
        let rating = if self.rating_count == Some(0) {
            None
        } else {
            self.average_rating
                .and_then(|avg| rating_from_scale(avg, 5.0, self.rating_count))
        };
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.as_ref().map(|c| format!("{base_url}{c}")),
            description: md.build(),
            genres: self
                .categories
                .iter()
                .map(|cat| {
                    if lang == "ar" {
                        cat.name.clone()
                    } else {
                        cat.name_en.clone()
                    }
                })
                .collect(),
            status,
            rating,
            memo: slug_memo(&self.public_slug),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_field_names,
    reason = "matches upstream API field names"
)]
pub(crate) struct LatestChapterDto {
    pub(crate) manga_id: String,
    manga_title: String,
    manga_cover: Option<String>,
    manga_public_slug: String,
    pub(crate) manga_content_locale: String,
}

impl LatestChapterDto {
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: self.manga_id.clone(),
            title: Some(self.manga_title.clone()),
            thumbnail_url: self.manga_cover.as_ref().map(|c| format!("{base_url}{c}")),
            memo: slug_memo(&self.manga_public_slug),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: String,
    title: Option<String>,
    #[serde(deserialize_with = "de_f64")]
    chapter_number: f64,
    views: Option<i64>,
    created_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, slug: &str, lang: &str) -> SChapter {
        let site_number = chapter_number_string(self.chapter_number);
        let label = if lang == "ar" {
            "الفصل"
        } else {
            "Chapter"
        };
        let name = match self.title.as_deref() {
            Some(title) if !title.is_empty() => format!("{label} {site_number}: {title}"),
            _ => format!("{label} {site_number}"),
        };
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
        memo.insert("number".to_owned(), Value::String(site_number.clone()));
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter chapter_number is f32 in the protocol"
        )]
        let chapter_number = self.chapter_number as f32;
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number,
            number: Some(site_number),
            date_upload: parse_instant(self.created_at.as_deref()),
            stats: ChapterStats {
                views: self.views,
                ..Default::default()
            },
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageDto {
    pub(crate) image_url: String,
}

fn slug_memo(slug: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
    memo
}

fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn de_f64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let val = Value::deserialize(deserializer)?;
    match val {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| serde::de::Error::custom("invalid f64")),
        Value::String(s) => s
            .parse::<f64>()
            .map_err(|err| serde::de::Error::custom(err.to_string())),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            Err(serde::de::Error::custom("expected number or string"))
        }
    }
}

fn de_opt_f64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    let val = Option::<Value>::deserialize(deserializer)?;
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("invalid f64")),
        Some(Value::String(s)) => s
            .parse::<f64>()
            .map(Some)
            .map_err(|err| serde::de::Error::custom(err.to_string())),
        Some(Value::Bool(_) | Value::Array(_) | Value::Object(_)) => {
            Err(serde::de::Error::custom("expected number, string, or null"))
        }
    }
}

fn de_opt_i32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i32>, D::Error> {
    let val = Option::<Value>::deserialize(deserializer)?;
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("invalid i32")),
        Some(Value::String(s)) => s
            .parse::<i32>()
            .map(Some)
            .map_err(|err| serde::de::Error::custom(err.to_string())),
        _ => Err(serde::de::Error::custom(
            "expected integer, string, or null",
        )),
    }
}
