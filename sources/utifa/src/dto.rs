use ext_common::api::{SChapter, SManga};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub message: String,
    pub data: Option<T>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaListBody<'a> {
    pub page_num: i32,
    pub page_size: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyword: Option<&'a str>,
    pub order_by: &'a str,
    pub order: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grade: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_status: Option<&'a str>,
}

#[derive(Deserialize)]
pub(crate) struct MangaPageDto {
    pub records: Vec<MangaDto>,
    pub current: i64,
    pub pages: i64,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    id: i64,
    title: String,
    cover: Option<String>,
    description: Option<String>,
    author: Option<String>,
    genres: Option<Vec<String>>,
    update_status: Option<String>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self, api_url: &str) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.as_ref().map(|cover| format!("{api_url}{cover}")),
            description: self.description.clone(),
            author: self.author.clone(),
            genre: self.genres.as_ref().map(|genres| genres.join(", ")),
            status: match self.update_status.as_deref() {
                Some("0") => 1,
                Some("1") => 2,
                _ => 0,
            },
            ..SManga::default()
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: i64,
    title: String,
    update_time: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        SChapter {
            url: self.id.to_string(),
            name: self.title.clone(),
            date_upload: self.update_time.as_deref().map_or(0, parse_instant),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    pub chapters: Vec<FileDto>,
}

#[derive(Deserialize)]
pub(crate) struct FileDto {
    pub url: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct CategoryDto {
    pub key: String,
    pub label: String,
    pub value: Vec<CategoryOptionDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct CategoryOptionDto {
    pub label: String,
    pub value: String,
}

fn parse_instant(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_list_body_omits_empty_filters() {
        let body = MangaListBody {
            page_num: 2,
            page_size: 24,
            keyword: None,
            order_by: "views",
            order: "desc",
            theme: None,
            grade: None,
            update_status: None,
        };
        assert_eq!(
            serde_json::to_string(&body).unwrap(),
            r#"{"pageNum":2,"pageSize":24,"orderBy":"views","order":"desc"}"#
        );
    }

    #[test]
    fn manga_list_body_keeps_every_set_field() {
        let body = MangaListBody {
            page_num: 1,
            page_size: 24,
            keyword: Some("love"),
            order_by: "updateTime",
            order: "asc",
            theme: Some("romance"),
            grade: Some("R"),
            update_status: Some("1"),
        };
        assert_eq!(
            serde_json::to_string(&body).unwrap(),
            r#"{"pageNum":1,"pageSize":24,"keyword":"love","orderBy":"updateTime","order":"asc","theme":"romance","grade":"R","updateStatus":"1"}"#
        );
    }

    #[test]
    fn parses_an_offset_instant() {
        assert_eq!(
            parse_instant("2026-06-27T01:05:24.000+08:00"),
            1_782_493_524_000
        );
        assert_eq!(parse_instant("2026-06-26T17:05:24.000Z"), 1_782_493_524_000);
    }

    #[test]
    fn unparsable_dates_fall_back_to_zero() {
        assert_eq!(parse_instant("yesterday"), 0);
    }

    #[test]
    fn maps_the_api_status_codes() {
        let dto = |status: Option<&str>| MangaDto {
            id: 1,
            title: "t".to_owned(),
            cover: None,
            description: None,
            author: None,
            genres: None,
            update_status: status.map(str::to_owned),
            chapters: Vec::new(),
        };
        assert_eq!(dto(Some("0")).to_smanga("api").status, 1);
        assert_eq!(dto(Some("1")).to_smanga("api").status, 2);
        assert_eq!(dto(None).to_smanga("api").status, 0);
    }

    #[test]
    fn builds_the_thumbnail_from_the_api_prefix() {
        let dto = MangaDto {
            id: 7,
            title: "t".to_owned(),
            cover: Some("/media/common/x".to_owned()),
            description: None,
            author: None,
            genres: Some(vec!["a".to_owned(), "b".to_owned()]),
            update_status: None,
            chapters: Vec::new(),
        };
        let manga = dto.to_smanga("https://example.org/api");
        assert_eq!(manga.url, "7");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://example.org/api/media/common/x")
        );
        assert_eq!(manga.genre.as_deref(), Some("a, b"));
    }
}
