use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct EncryptedResponse {
    pub data: String,
}

#[derive(Deserialize)]
pub(crate) struct LatestChaptersDto {
    pub releases: Vec<LatestReleaseDto>,
}

#[derive(Deserialize)]
pub(crate) struct LatestReleaseDto {
    pub manga: BrowseManga,
}

#[derive(Deserialize)]
pub(crate) struct SearchMangaDto {
    pub mangas: Vec<BrowseManga>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseManga {
    pub id: i64,
    pub title: String,
    pub cover: Option<String>,
    #[serde(rename = "is_novel")]
    pub is_novel: bool,
}

#[derive(Deserialize)]
pub(crate) struct FilterDto {
    pub name: String,
    pub id: i64,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(rename = "mangaData")]
    pub manga_data: Manga,
    #[serde(rename = "mangaReleases")]
    pub manga_releases: Vec<ChapterRelease>,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    pub id: i64,
    pub cover: Option<String>,
    pub title: String,
    pub summary: Option<String>,
    pub artists: Vec<NameDto>,
    pub authors: Vec<NameDto>,
    #[serde(rename = "story_status")]
    pub status: i32,
    #[serde(rename = "type")]
    pub kind: TypeDto,
    pub categories: Vec<NameDto>,
    #[serde(rename = "translation_status")]
    pub tl_status: i32,
    pub synonyms: Option<String>,
    #[serde(rename = "arabic_title")]
    pub ar_title: Option<String>,
    pub japanese: Option<String>,
    pub english: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct TypeDto {
    pub name: String,
    pub title: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterRelease {
    pub id: i64,
    pub chapter: serde_json::Value,
    pub title: String,
    #[serde(rename = "team_name")]
    pub team_name: String,
    #[serde(rename = "created_at")]
    pub created_at: String,
}

#[derive(Deserialize)]
pub(crate) struct ReleaseDto {
    #[serde(rename = "hq_pages")]
    pub hq_pages: String,
}

impl ReleaseDto {
    pub(crate) fn pages(&self) -> Vec<&str> {
        self.hq_pages
            .split("\r\n")
            .filter(|path| !path.trim().is_empty())
            .collect()
    }
}
