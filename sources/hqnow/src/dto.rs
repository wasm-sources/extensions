use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Envelope<T> {
    pub data: Option<T>,
    #[serde(default)]
    pub errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
pub(crate) struct GraphQlError {
    pub message: String,
}

#[derive(Deserialize)]
pub(crate) struct HqsByFiltersDto {
    #[serde(rename = "getHqsByFilters")]
    pub items: Vec<ComicBookDto>,
}

#[derive(Deserialize)]
pub(crate) struct RecentlyUpdatedHqsDto {
    #[serde(rename = "getRecentlyUpdatedHqs")]
    pub items: Vec<ComicBookDto>,
}

#[derive(Deserialize)]
pub(crate) struct HqsByNameDto {
    #[serde(rename = "getHqsByName")]
    pub items: Vec<ComicBookDto>,
}

#[derive(Deserialize)]
pub(crate) struct HqsByIdDto {
    #[serde(rename = "getHqsById")]
    pub items: Vec<ComicBookDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterByIdDto {
    #[serde(rename = "getChapterById")]
    pub chapter: ChapterDto,
}

#[derive(Deserialize)]
pub(crate) struct ComicBookDto {
    #[serde(rename = "capitulos", default)]
    pub chapters: Vec<ChapterDto>,
    #[serde(rename = "hqCover", default, deserialize_with = "null_as_empty")]
    pub cover: String,
    pub id: i32,
    pub name: String,
    #[serde(rename = "publisherName", default)]
    pub publisher_name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub synopsis: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(default)]
    pub id: i32,
    pub name: String,
    pub number: String,
    #[serde(default)]
    pub pictures: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "pictureUrl")]
    pub picture_url: String,
}

fn null_as_empty<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_cover_reads_as_an_empty_string() {
        let dto: ComicBookDto =
            serde_json::from_str(r#"{"id":1,"name":"Love","status":"Concluído"}"#).unwrap();
        assert_eq!(dto.cover, "");
        assert!(dto.chapters.is_empty());
    }

    #[test]
    fn a_null_cover_reads_as_an_empty_string() {
        let dto: ComicBookDto =
            serde_json::from_str(r#"{"id":1,"name":"Love","hqCover":null}"#).unwrap();
        assert_eq!(dto.cover, "");
    }

    #[test]
    fn a_present_cover_is_kept() {
        let dto: ComicBookDto = serde_json::from_str(
            r#"{"id":1,"name":"Love","hqCover":"http://x/1.jpg","capitulos":[{"name":"","number":"1"}]}"#,
        )
        .unwrap();
        assert_eq!(dto.cover, "http://x/1.jpg");
        assert_eq!(dto.chapters.len(), 1);
        assert_eq!(dto.chapters.first().unwrap().id, 0);
    }
}
