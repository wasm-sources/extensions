use ext_common::api::{SChapter, SourceError};

#[derive(serde::Deserialize)]
pub(crate) struct ChapterListResponse {
    #[serde(default)]
    data: Vec<ChapterDto>,
}

impl ChapterListResponse {
    pub(crate) fn into_schapters(self, manga_slug: &str) -> Vec<SChapter> {
        self.data
            .into_iter()
            .map(|chapter| chapter.into_schapter(manga_slug))
            .collect()
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ChapterDto {
    chapter_name: String,
    chapter_slug: String,
    #[serde(default)]
    updated_at: Option<String>,
}

impl ChapterDto {
    fn into_schapter(self, manga_slug: &str) -> SChapter {
        SChapter {
            url: format!("/read/{manga_slug}/{}", self.chapter_slug),
            name: self.chapter_name,
            date_upload: self
                .updated_at
                .as_deref()
                .map_or(0, crate::date::parse_instant),
            ..SChapter::default()
        }
    }
}

pub(crate) fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, SourceError> {
    serde_json::from_str(text).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_chapters_to_read_urls() {
        let json = r#"{"success":true,"data":[{"chapter_name":"Chapter 1","chapter_slug":"chapter-1","updated_at":"2026-11-17T21:48:10.000000Z"}]}"#;
        let response: ChapterListResponse = parse(json).unwrap();
        let chapters = response.into_schapters("19-dayss");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/read/19-dayss/chapter-1");
        assert_eq!(chapters.first().unwrap().name, "Chapter 1");
        assert_eq!(chapters.first().unwrap().date_upload, 1_794_952_090_000);
    }

    #[test]
    fn defaults_to_an_empty_chapter_list() {
        let response: ChapterListResponse = parse(r#"{"success":false}"#).unwrap();
        assert_eq!(response.into_schapters("x"), Vec::new());
    }
}
