use chrono::DateTime;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::slug::to_slug;

fn one() -> i32 {
    1
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "serde requires a Result from a deserialize_with function"
)]
fn lenient_i32<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<i32, D::Error> {
    let value = Value::deserialize(deserializer).unwrap_or(Value::Null);
    Ok(match value {
        Value::Number(number) => number
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or(1),
        Value::String(text) => text.trim().parse().unwrap_or(1),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => 1,
    })
}

pub(crate) fn parse_instant(text: Option<&str>) -> i64 {
    text.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn memo_with_slug(slug: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("mangaSlug".to_owned(), Value::String(slug.to_owned()));
    memo
}

pub(crate) fn memo_string<'a>(memo: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    memo.get(key).and_then(Value::as_str)
}

#[derive(Deserialize)]
pub(crate) struct BootstrapResponse {
    pub data: BootstrapData,
}

#[derive(Deserialize)]
pub(crate) struct BootstrapData {
    #[serde(rename = "endpoint_api")]
    pub endpoint_api: String,
}

#[derive(Deserialize)]
pub(crate) struct ListResponse {
    pub data: ListData,
}

#[derive(Deserialize)]
pub(crate) struct ListData {
    #[serde(default)]
    pub comics: Vec<ComicDto>,
    #[serde(default = "one", deserialize_with = "lenient_i32")]
    pub page: i32,
    #[serde(default = "one", rename = "totalPage")]
    pub total_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    #[serde(rename = "mangaId")]
    pub manga_id: i64,
    #[serde(rename = "mangaName")]
    pub manga_name: String,
    #[serde(default, rename = "coverImage")]
    pub cover_image: Option<String>,
}

impl ComicDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.manga_id.to_string(),
            title: Some(self.manga_name.clone()),
            thumbnail_url: self.cover_image.clone(),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: memo_with_slug(&format!("{}-{}", to_slug(&self.manga_name), self.manga_id)),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct DetailResponse {
    pub data: DetailDto,
}

#[derive(Deserialize)]
pub(crate) struct DetailDto {
    #[serde(rename = "mangaId")]
    pub manga_id: i64,
    #[serde(rename = "mangaName")]
    pub manga_name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, rename = "coverImage")]
    pub cover_image: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, rename = "gender_text")]
    pub genre_text: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default, rename = "full_tags")]
    pub full_tags: Vec<TagDto>,
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    #[serde(rename = "tag_name")]
    pub tag_name: String,
}

impl DetailDto {
    pub(crate) fn to_smanga(&self, url: &str) -> SManga {
        let mut genre = self
            .full_tags
            .iter()
            .map(|tag| tag.tag_name.clone())
            .collect::<Vec<_>>();
        genre.extend(self.genre_text.clone());
        genre.extend(self.kind.clone());
        let status = match self.status.as_deref() {
            Some("Đang tiến hành") => 1,
            Some("Hoàn thành") => 2,
            _ => 0,
        };
        SManga {
            url: url.to_owned(),
            title: Some(self.manga_name.clone()),
            thumbnail_url: self.cover_image.clone(),
            artist: None,
            author: None,
            description: self.description.clone(),
            genre: Some(genre.join(", ")),
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: memo_with_slug(&format!("{}-{}", to_slug(&self.manga_name), self.manga_id)),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    pub data: ChapterListData,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListData {
    #[serde(default)]
    pub comics: Vec<ChapterDto>,
    #[serde(default = "one", rename = "totalPage")]
    pub total_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "chapterId")]
    pub chapter_id: i64,
    #[serde(default, rename = "chapterTitle")]
    pub chapter_title: Option<String>,
    #[serde(default, rename = "chapterNumber")]
    pub chapter_number: Option<String>,
    #[serde(default, rename = "publishedDate")]
    pub published_date: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let number = self
            .chapter_number
            .as_deref()
            .or(self.chapter_title.as_deref());
        let name = format!(
            "Chapter {}",
            number.map_or_else(|| self.chapter_id.to_string(), str::to_owned)
        );
        let mut memo = memo_with_slug(manga_slug);
        if let Some(number) = &self.chapter_number {
            memo.insert("num".to_owned(), Value::String(number.clone()));
        }
        SChapter {
            url: self.chapter_id.to_string(),
            name,
            chapter_number: self
                .chapter_number
                .as_deref()
                .and_then(|value| value.trim().parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: None,
            date_upload: parse_instant(self.published_date.as_deref()),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    pub data: ChapterDataDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDataDto {
    #[serde(default, rename = "image_urls")]
    pub image_urls: Vec<String>,
    #[serde(default, rename = "encrypted_images")]
    pub encrypted_images: Option<EncryptedDto>,
}

#[derive(Deserialize)]
pub(crate) struct EncryptedDto {
    pub iv: String,
    #[serde(rename = "encrypted_data")]
    pub encrypted_data: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_instants() {
        assert_eq!(
            parse_instant(Some("2026-12-06T04:36:15.000000Z")),
            1_796_531_775_000
        );
        assert_eq!(
            parse_instant(Some("2026-12-06T06:36:15+02:00")),
            1_796_531_775_000
        );
        assert_eq!(parse_instant(Some("nope")), 0);
        assert_eq!(parse_instant(None), 0);
    }

    #[test]
    fn chapter_names_fall_back_to_the_title_then_the_id() {
        let dto = ChapterDto {
            chapter_id: 7,
            chapter_title: Some("Chapter 1".to_owned()),
            chapter_number: Some("1.5".to_owned()),
            published_date: None,
        };
        let chapter = dto.to_schapter("slug-7");
        assert_eq!(chapter.name, "Chapter 1.5");
        assert!((chapter.chapter_number - 1.5).abs() < f32::EPSILON);
        assert_eq!(memo_string(&chapter.memo, "num"), Some("1.5"));

        let dto = ChapterDto {
            chapter_id: 7,
            chapter_title: Some("Extra".to_owned()),
            chapter_number: None,
            published_date: None,
        };
        let chapter = dto.to_schapter("slug-7");
        assert_eq!(chapter.name, "Chapter Extra");
        assert_eq!(chapter.chapter_number, -1.0);
        assert_eq!(memo_string(&chapter.memo, "num"), None);
    }
}
