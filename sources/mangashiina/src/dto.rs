use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct CatalogDto {
    pub mangas: Vec<MangaDto>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct MangaDto {
    id: i32,
    pub titulo: String,
    portada: Option<String>,
    pub tipo: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(rename = "totalViews", default)]
    pub total_views: i64,
    #[serde(rename = "latest_update_at")]
    pub latest_update_at: Option<String>,
    #[serde(rename = "published_at")]
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct DetailsDto {
    titulo: String,
    #[serde(rename = "titulo_original")]
    titulo_original: Option<String>,
    portada: Option<String>,
    tipo: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    descripcion: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChaptersDto {
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i32,
    #[serde(rename = "chapter_number")]
    chapter_number: f64,
    title: String,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
    #[serde(rename = "is_paid")]
    is_paid: bool,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    #[serde(default)]
    pub images: Vec<String>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct FilterData {
    pub types: Vec<String>,
    pub genres: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesRefDto {
    #[serde(rename = "ero_seri")]
    pub ero_seri: String,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.titulo.clone()),
            thumbnail_url: self.portada.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl DetailsDto {
    pub(crate) fn to_smanga(&self, manga_url: &str) -> SManga {
        let mut genre_names: Vec<String> = Vec::new();
        for name in self.tipo.iter().chain(self.genres.iter()) {
            if !genre_names.contains(name) {
                genre_names.push(name.clone());
            }
        }
        let synopsis = self
            .descripcion
            .as_deref()
            .map(|text| text.replace("\r\n", "\n"))
            .map(|text| text.strip_prefix(&self.titulo).unwrap_or(&text).to_owned())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        let original = self
            .titulo_original
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| format!("Título original: {text}"));
        let sections: Vec<String> = synopsis.into_iter().chain(original).collect();
        SManga {
            url: manga_url.to_owned(),
            title: Some(self.titulo.clone()),
            thumbnail_url: self.portada.clone(),
            description: (!sections.is_empty()).then(|| sections.join("\n\n")),
            genre: (!genre_names.is_empty()).then(|| genre_names.join(", ")),
            genres: genre_names,
            alt_titles: self.titulo_original.iter().cloned().collect(),
            status: match self
                .status
                .as_deref()
                .unwrap_or_default()
                .to_lowercase()
                .as_str()
            {
                "ongoing" => 1,
                "completed" => 2,
                "hiatus" => 6,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl ChapterDto {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    pub(crate) fn to_schapter(&self) -> SChapter {
        SChapter {
            url: self.id.to_string(),
            name: self.title.clone(),
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number,
            )),
            content_access: if self.is_paid {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: self.chapter_number as f32,
            date_upload: self
                .created_at
                .as_deref()
                .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
                .map_or(0, |date| date.timestamp_millis()),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub(crate) fn manga_memo(id: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::from(id));
    memo
}
