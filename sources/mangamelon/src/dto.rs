use ext_common::api::{SChapter, SManga};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const MANGA_ID_MEMO: &str = "mangaId";

#[derive(Serialize)]
pub(crate) struct MangaListRequest {
    pub search: String,
    pub genre: String,
    pub lang: String,
    pub sort: String,
    #[serde(rename = "includeNsfw")]
    pub include_nsfw: bool,
    pub limit: i32,
    pub skip: i32,
}

#[derive(Serialize)]
pub(crate) struct MangaGetRequest {
    pub target: String,
    #[serde(rename = "withReviews")]
    pub with_reviews: bool,
}

#[derive(Serialize)]
pub(crate) struct ChapterListRequest {
    pub target: String,
    pub status: i32,
    pub limit: i32,
    pub skip: i32,
    pub pending: String,
    pub force: bool,
}

#[derive(Serialize)]
pub(crate) struct ChapterGetRequest {
    pub target: String,
    pub all: bool,
}

#[derive(Deserialize)]
pub(crate) struct MangaListResponse {
    pub list: Vec<MangaDto>,
    #[serde(default = "minus_one")]
    pub total: i64,
}

const fn minus_one() -> i64 {
    -1
}

#[derive(Deserialize)]
pub(crate) struct MangaGetResponse {
    pub manga: MangaDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterGetResponse {
    pub chapter: ChapterDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: String,
    title: String,
    cover: Option<String>,
    desc: Option<String>,
    status: Option<String>,
    authors: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
}

impl MangaDto {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.clone().unwrap_or_default()),
            description: self.desc.clone(),
            author: self.authors.clone(),
            genre: Some(self.genres.join(", ")),
            status: manga_status(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    title: String,
    #[serde(default)]
    seq: i32,
    updated: Option<String>,
    #[serde(default)]
    pub pages: Vec<PageDto>,
}

impl ChapterDto {
    pub(crate) fn to_s_chapter(&self, manga_id: &str) -> SChapter {
        let mut memo = serde_json::Map::new();
        memo.insert(MANGA_ID_MEMO.to_owned(), Value::from(manga_id.to_owned()));
        SChapter {
            url: self.id.clone(),
            name: self.title.clone(),
            memo,
            date_upload: self
                .updated
                .as_deref()
                .filter(|updated| !updated.starts_with("0001-"))
                .map_or(0, crate::parse_instant),
            ..SChapter::default()
        }
    }

    #[must_use]
    pub(crate) fn seq(&self) -> i32 {
        self.seq
    }
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub url: String,
    #[serde(default)]
    pub seq: i32,
}

pub(crate) fn manga_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("licensed") => 3,
        Some("on hiatus" | "hiatus") => 6,
        Some("cancelled" | "canceled") => 5,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_the_tachiyomi_constants() {
        assert_eq!(manga_status(Some("Ongoing")), 1);
        assert_eq!(manga_status(Some("completed")), 2);
        assert_eq!(manga_status(Some("Licensed")), 3);
        assert_eq!(manga_status(Some("On Hiatus")), 6);
        assert_eq!(manga_status(Some("Canceled")), 5);
        assert_eq!(manga_status(None), 0);
    }

    #[test]
    fn chapter_memos_carry_the_manga_id_and_skip_the_zero_date() {
        let chapter = ChapterDto {
            id: "abc".to_owned(),
            title: "Chapter 1".to_owned(),
            seq: 1,
            updated: Some("0001-01-01T00:00:00Z".to_owned()),
            pages: Vec::new(),
        };
        let parsed = chapter.to_s_chapter("manga");
        assert_eq!(parsed.url, "abc");
        assert_eq!(
            parsed.memo.get(MANGA_ID_MEMO).and_then(Value::as_str),
            Some("manga")
        );
        assert_eq!(parsed.date_upload, 0);
        let dated = ChapterDto {
            updated: Some("2026-06-10T03:10:42Z".to_owned()),
            ..chapter
        };
        assert_eq!(
            dated.to_s_chapter("manga").date_upload,
            crate::parse_instant("2026-06-10T03:10:42Z")
        );
    }

    #[test]
    fn list_request_bodies_keep_every_default_field() {
        let request = MangaListRequest {
            search: String::new(),
            genre: String::new(),
            lang: "en".to_owned(),
            sort: "popular".to_owned(),
            include_nsfw: true,
            limit: 36,
            skip: 0,
        };
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"search":"","genre":"","lang":"en","sort":"popular","includeNsfw":true,"limit":36,"skip":0}"#
        );
    }
}
