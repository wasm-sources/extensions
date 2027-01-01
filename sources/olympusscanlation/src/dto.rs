use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct RankingResponse {
    #[serde(default)]
    pub data: Vec<MangaData>,
    #[serde(default, rename = "current_page")]
    pub current_page: i32,
    #[serde(default, rename = "last_page")]
    pub last_page: i32,
}

impl RankingResponse {
    pub(crate) fn has_next_page(&self) -> bool {
        self.current_page < self.last_page
    }
}

#[derive(Deserialize)]
pub(crate) struct SeriesListResponse {
    #[serde(default)]
    pub data: Vec<MangaData>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    pub data: SeriesPayload,
}

#[derive(Deserialize)]
pub(crate) struct SeriesPayload {
    pub series: SeriesPage,
}

#[derive(Deserialize)]
pub(crate) struct SeriesPage {
    #[serde(default)]
    pub data: Vec<MangaData>,
    #[serde(default, rename = "current_page")]
    pub current_page: i32,
    #[serde(default, rename = "last_page")]
    pub last_page: i32,
}

impl SeriesPage {
    pub(crate) fn has_next_page(&self) -> bool {
        self.current_page < self.last_page
    }
}

#[derive(Deserialize)]
pub(crate) struct LatestResponse {
    #[serde(default)]
    pub data: Vec<LatestManga>,
    #[serde(default, rename = "current_page")]
    pub current_page: i32,
    #[serde(default, rename = "last_page")]
    pub last_page: i32,
}

impl LatestResponse {
    pub(crate) fn has_next_page(&self) -> bool {
        self.current_page < self.last_page
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaData {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub status: Option<StatusData>,
    #[serde(default)]
    pub genres: Option<Vec<FilterData>>,
}

impl MangaData {
    pub(crate) fn is_comic(&self) -> bool {
        self.kind.as_deref() == Some("comic")
    }

    pub(crate) fn genre_names(&self) -> Option<String> {
        self.genres.as_ref().map(|genres| {
            genres
                .iter()
                .map(|genre| genre.name.trim())
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct LatestManga {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

impl LatestManga {
    pub(crate) fn is_comic(&self) -> bool {
        self.kind.as_deref() == Some("comic")
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailResponse {
    pub data: MangaData,
}

#[derive(Deserialize)]
pub(crate) struct StatusData {
    #[serde(default)]
    pub id: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPayload {
    #[serde(default)]
    pub data: Vec<ChapterData>,
    pub meta: ChapterMeta,
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterMeta {
    #[serde(default)]
    pub total: usize,
}

#[derive(Deserialize)]
pub(crate) struct FilterData {
    #[serde(default)]
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_data_tolerates_missing_optional_fields() {
        let manga: MangaData =
            serde_json::from_str(r#"{"id":4,"name":"A","slug":"a","type":"comic"}"#).unwrap();
        assert!(manga.is_comic());
        assert_eq!(manga.cover, None);
        assert_eq!(manga.genre_names(), None);
    }

    #[test]
    fn genres_are_trimmed_and_joined() {
        let manga: MangaData = serde_json::from_str(
            r#"{"id":1,"name":"A","slug":"a","genres":[{"id":1,"name":" Reencarnación "},{"id":2,"name":"Shonen"}]}"#,
        )
        .unwrap();
        assert_eq!(
            manga.genre_names().as_deref(),
            Some("Reencarnación, Shonen")
        );
    }

    #[test]
    fn paging_depends_on_current_and_last_page() {
        let response: RankingResponse =
            serde_json::from_str(r#"{"data":[],"current_page":1,"last_page":14}"#).unwrap();
        assert!(response.has_next_page());
        let response: RankingResponse =
            serde_json::from_str(r#"{"data":[],"current_page":14,"last_page":14}"#).unwrap();
        assert!(!response.has_next_page());
    }
}
