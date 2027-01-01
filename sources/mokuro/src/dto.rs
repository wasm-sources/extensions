use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct LibraryDto {
    #[serde(default)]
    pub series: Vec<LibrarySeriesDto>,
}

#[derive(Deserialize)]
pub(crate) struct LibrarySeriesDto {
    pub name: String,
    #[serde(default)]
    pub cover: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct LibrarySeriesDetailDto {
    #[serde(default)]
    pub volumes: Vec<LibraryVolumeDto>,
}

#[derive(Deserialize)]
pub(crate) struct LibraryVolumeDto {
    #[serde(default)]
    pub cover: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct CatalogDto {
    pub series: Vec<CatalogSeriesDto>,
}

#[derive(Deserialize)]
pub(crate) struct CatalogSeriesDto {
    #[serde(rename = "series_title")]
    pub series_title: String,
    #[serde(rename = "external_ids", default)]
    pub external_ids: Option<ExternalIdsDto>,
    #[serde(default)]
    pub titles: Option<TitlesDto>,
    #[serde(default)]
    pub synonyms: Vec<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(rename = "updated_at", default)]
    pub updated_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ExternalIdsDto {
    #[serde(default)]
    pub anilist: Option<i64>,
    #[serde(default)]
    pub mal: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct TitlesDto {
    #[serde(default)]
    pub native: Option<String>,
    #[serde(default)]
    pub romaji: Option<String>,
    #[serde(default)]
    pub english: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetailDto {
    #[serde(rename = "series_title")]
    pub series_title: String,
    #[serde(default)]
    pub volumes: Vec<VolumeDto>,
}

#[derive(Deserialize)]
pub(crate) struct VolumeDto {
    #[serde(rename = "volume_title")]
    pub volume_title: String,
    #[serde(rename = "mokuro_modified", default)]
    pub mokuro_modified: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct MokuroDto {
    pub pages: Vec<MokuroPageDto>,
}

#[derive(Deserialize)]
pub(crate) struct MokuroPageDto {
    #[serde(rename = "img_path")]
    pub img_path: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct ImageRequest {
    pub name: String,
    pub offset: i64,
    #[serde(rename = "compressedSize")]
    pub compressed_size: i64,
    pub method: i32,
}
