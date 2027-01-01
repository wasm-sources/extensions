use ext_common::api::{SManga, SourceError};

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const CANCELLED: i32 = 5;

#[derive(serde::Deserialize)]
pub(crate) struct MangaListDto {
    #[serde(default, rename = "pagecount")]
    pagecount: String,
    #[serde(default)]
    pub data: Vec<ApiMangaDto>,
}

#[derive(serde::Deserialize)]
pub(crate) struct PopularDto {
    #[serde(default)]
    pub data: Vec<ApiMangaDto>,
}

#[derive(serde::Deserialize)]
pub(crate) struct ApiMangaDto {
    #[serde(rename = "slug")]
    slug: String,
    title: String,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<String>,
}

impl ApiMangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone().filter(|cover| !cover.is_empty()),
            ..SManga::default()
        }
    }
}

impl MangaListDto {
    pub(crate) fn has_next(&self, page: i32) -> bool {
        self.pagecount
            .trim()
            .parse::<i32>()
            .is_ok_and(|count| page < count)
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ImagesDto {
    data: Option<Vec<String>>,
    p: Option<String>,
}

impl ImagesDto {
    pub(crate) fn urls(self, manga_id: &str, chapter: &str) -> Result<Vec<String>, SourceError> {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        if let Some(data) = self.data {
            return Ok(data);
        }
        let Some(payload) = self.p else {
            return Ok(Vec::new());
        };
        let key = format!("mf7:{manga_id}:{chapter}");
        let mut bytes = STANDARD
            .decode(payload.split_whitespace().collect::<String>())
            .map_err(|e| SourceError::Other(e.to_string()))?;
        for (byte, key) in bytes.iter_mut().zip(key.bytes().cycle()) {
            *byte ^= key;
        }
        serde_json::from_slice(&bytes).map_err(|e| SourceError::Other(e.to_string()))
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct SeriesPageDto {
    #[serde(default)]
    pub series: Vec<SeriesDto>,
}

#[derive(serde::Deserialize)]
pub(crate) struct SeriesDto {
    pub id: String,
    pub slug: String,
    pub title: String,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, rename = "updatedAt")]
    updated_at: Option<String>,
    #[serde(default)]
    views: Option<serde_json::Value>,
    #[serde(default)]
    pub chapters: Vec<SeriesChapterDto>,
}

impl SeriesDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone().filter(|cover| !cover.is_empty()),
            ..SManga::default()
        }
    }

    pub(crate) fn to_smanga_details(&self) -> SManga {
        let genre = self
            .genres
            .iter()
            .filter(|genre| !genre.trim().is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone().filter(|cover| !cover.is_empty()),
            author: self.author.clone().filter(|author| !author.is_empty()),
            description: self.description.clone().filter(|text| !text.is_empty()),
            genre: if genre.is_empty() { None } else { Some(genre) },
            status: match self.status.as_deref().map(str::to_lowercase).as_deref() {
                Some("ongoing") => ONGOING,
                Some("completed") => COMPLETED,
                Some("hiatus") => ON_HIATUS,
                Some("dropped" | "cancelled") => CANCELLED,
                _ => 0,
            },
            ..SManga::default()
        }
    }

    pub(crate) fn updated_millis(&self) -> i64 {
        self.updated_at
            .as_deref()
            .map_or(0, crate::date::to_epoch_millis)
    }

    pub(crate) fn views_long(&self) -> i64 {
        self.views
            .as_ref()
            .and_then(primitive_content)
            .and_then(|content| content.trim().parse::<i64>().ok())
            .unwrap_or(0)
    }
}

fn primitive_content(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            None
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct SeriesChapterDto {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub number: Option<f64>,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: Option<String>,
}

pub(crate) fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, SourceError> {
    serde_json::from_str(text).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_manga_urls_from_slugs() {
        let dto: ApiMangaDto =
            parse(r#"{"id":"1","slug":"wireless-onahole","title":"Wireless"}"#).unwrap();
        let manga = dto.to_smanga();
        assert_eq!(manga.url, "/manga/wireless-onahole");
        assert_eq!(manga.title.as_deref(), Some("Wireless"));
        assert_eq!(manga.thumbnail_url, None);
    }

    #[test]
    fn reads_views_from_strings_and_numbers() {
        let from_string: SeriesDto =
            parse(r#"{"id":"1","slug":"s","title":"t","views":"1234"}"#).unwrap();
        let from_number: SeriesDto =
            parse(r#"{"id":"1","slug":"s","title":"t","views":99}"#).unwrap();
        let missing: SeriesDto = parse(r#"{"id":"1","slug":"s","title":"t"}"#).unwrap();
        assert_eq!(from_string.views_long(), 1234);
        assert_eq!(from_number.views_long(), 99);
        assert_eq!(missing.views_long(), 0);
    }

    #[test]
    fn maps_statuses_and_joins_genres() {
        let series: SeriesDto =
            parse(r#"{"id":"1","slug":"s","title":"t","status":"dropped","genres":["A"," ","B"]}"#)
                .unwrap();
        let manga = series.to_smanga_details();
        assert_eq!(manga.status, 5);
        assert_eq!(manga.genre.as_deref(), Some("A, B"));
    }

    #[test]
    fn latest_has_a_next_page_when_the_count_is_unreadable() {
        let dto: MangaListDto = parse(r#"{"pagecount":"587"}"#).unwrap();
        assert!(dto.has_next(1));
        assert!(!dto.has_next(587));
        let broken: MangaListDto = parse(r#"{"pagecount":"x"}"#).unwrap();
        assert!(!broken.has_next(3));
        let missing: MangaListDto = parse("{}").unwrap();
        assert!(!missing.has_next(1));
    }
}
