use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct Envelope<T> {
    pub result: TrpcResult<T>,
}

#[derive(Deserialize)]
pub(crate) struct TrpcResult<T> {
    pub data: TrpcData<T>,
}

#[derive(Deserialize)]
pub(crate) struct TrpcData<T> {
    pub json: T,
}

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    pub results: Vec<MangaSeries>,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct MangaSeries {
    id: String,
    title: String,
    slug: String,
    #[serde(rename = "coverUrl")]
    cover_url: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    title: String,
    #[serde(rename = "coverUrl")]
    cover_url: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    genres: Option<Vec<Genre>>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChaptersDto {
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub number: Value,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, rename = "publishedAt")]
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub pages: Vec<String>,
    #[serde(rename = "isUnlocked")]
    pub is_unlocked: bool,
    pub id: String,
    #[serde(rename = "seriesId")]
    pub series_id: String,
}

impl MangaSeries {
    pub(crate) fn to_smanga(&self, to_image: &dyn Fn(&str) -> String) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id.clone()));
        memo.insert("slug".to_owned(), Value::String(self.slug.clone()));
        memo.insert("type".to_owned(), Value::String(self.kind.clone()));
        SManga {
            url: format!("/{}/{}#{}", self.kind, self.slug, self.id),
            title: Some(self.title.clone()),
            thumbnail_url: Some(to_image(&self.cover_url)),
            description: None,
            genre: None,
            status: 0,
            author: None,
            artist: None,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo,
            ..Default::default()
        }
    }
}

impl SeriesDto {
    pub(crate) fn to_smanga(&self, to_image: &dyn Fn(&str) -> String) -> SManga {
        let mut genres: Vec<&str> = self.genres.as_ref().map_or_else(Vec::new, |genres| {
            genres.iter().map(|genre| genre.name.as_str()).collect()
        });
        genres.push(self.kind.as_str());
        let genre = genres
            .into_iter()
            .filter(|name| !name.trim().is_empty())
            .collect::<Vec<_>>()
            .join(", ")
            .replace('\u{60c}', ",");
        SManga {
            url: String::new(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(to_image(&self.cover_url)),
            description: self.description.clone(),
            genre: Some(genre),
            status: status_code(self.status.as_deref()),
            author: None,
            artist: None,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl Chapter {
    pub(crate) fn to_schapter(&self, manga_path: &str) -> SChapter {
        let number = primitive(&self.number);
        let name = match self.title.as_deref() {
            Some(title) if !title.trim().is_empty() => {
                if title.contains(&number) {
                    title.to_owned()
                } else {
                    format!("Chapter {number} - {title}")
                }
            }
            _ => format!("Chapter {number}"),
        };
        SChapter {
            url: format!("{manga_path}/chapter/{number}"),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: self
                .published_at
                .as_deref()
                .and_then(parse_instant)
                .unwrap_or(0),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub(crate) fn primitive(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        other @ (Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
            other.to_string()
        }
    }
}

pub(crate) fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_instant(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.timestamp_millis())
}

pub(crate) fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, SourceError> {
    let envelope: Vec<Envelope<T>> = serde_json::from_slice(body)
        .map_err(|error| SourceError::Other(format!("invalid trpc json: {error}")))?;
    envelope
        .into_iter()
        .next()
        .map(|response| response.result.data.json)
        .ok_or_else(|| SourceError::Other("empty trpc response".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_image(url: &str) -> String {
        format!("https://mangatime.org{url}")
    }

    #[test]
    fn series_manga_urls_and_memo_match_the_original() {
        let dto: MangaSeries = serde_json::from_str(
            r#"{"id":"abc","title":"Blue Lock","slug":"blue-lock","coverUrl":"/u/a.webp","type":"manga"}"#,
        )
        .unwrap();
        let manga = dto.to_smanga(&to_image);
        assert_eq!(manga.url, "/manga/blue-lock#abc");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://mangatime.org/u/a.webp")
        );
        assert_eq!(
            manga.memo.get("type").and_then(Value::as_str),
            Some("manga")
        );
    }

    #[test]
    fn details_join_genres_with_the_type() {
        let dto: SeriesDto = serde_json::from_str(
            r#"{"title":"T","coverUrl":"/c.webp","type":"manga",
                "genres":[{"name":"رياضة"},{"name":"أكشن"}],"status":"Hiatus"}"#,
        )
        .unwrap();
        let manga = dto.to_smanga(&to_image);
        assert_eq!(manga.genre.as_deref(), Some("رياضة, أكشن, manga"));
        assert_eq!(manga.status, STATUS_ON_HIATUS);
        assert_eq!(manga.url, "");
    }

    #[test]
    fn chapter_names_prefix_only_when_the_title_lacks_the_number() {
        let titled: Chapter = serde_json::from_str(
            r#"{"number":370,"title":"Chapter 370","publishedAt":"2026-11-21T11:16:15.340Z"}"#,
        )
        .unwrap();
        let chapter = titled.to_schapter("/manga/blue-lock");
        assert_eq!(chapter.name, "Chapter 370");
        assert_eq!(chapter.url, "/manga/blue-lock/chapter/370");
        assert_eq!(chapter.date_upload, 1_795_259_775_340);

        let bare: Chapter = serde_json::from_str(r#"{"number":7,"title":"Koleksiyon"}"#).unwrap();
        assert_eq!(bare.to_schapter("/manga/x").name, "Chapter 7 - Koleksiyon");
        let untitled: Chapter = serde_json::from_str(r#"{"number":8}"#).unwrap();
        assert_eq!(untitled.to_schapter("/manga/x").name, "Chapter 8");
        assert_eq!(untitled.to_schapter("/manga/x").date_upload, 0);
    }
}
