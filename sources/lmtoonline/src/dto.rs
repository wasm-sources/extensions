use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::Map;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MangaList {
    pub mangas: Vec<MangaDto>,
    pub total: i32,
    pub page_size: i32,
}

#[derive(Deserialize)]
pub struct MangaDetails {
    pub manga: MangaDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MangaDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub alternative_titles: Option<Vec<String>>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub cover_image: Option<String>,
    #[serde(rename = "type", default)]
    pub manga_type: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
}

impl MangaDto {
    pub fn into_smanga(self) -> SManga {
        let mut description = String::new();
        description.push_str(self.description.as_deref().unwrap_or("null"));
        description.push_str("\n\n");
        if let Some(alts) = self.alternative_titles.as_deref()
            && !alts.is_empty()
        {
            description.push_str("Nombres alternativos: ");
            description.push_str(&alts.join(", "));
        }
        let mut genre_parts = vec![
            self.manga_type
                .as_deref()
                .map_or_else(|| "null".to_owned(), capitalize_first),
        ];
        if let Some(genres) = self.genres {
            genre_parts.extend(genres);
        }
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover_image,
            author: self.author,
            artist: self.artist,
            description: Some(description),
            genre: Some(genre_parts.join(", ")),
            status: parse_status(self.status.as_deref()),
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub struct ChapterList {
    pub chapters: Vec<ChapterDto>,
    pub manga: MangaDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterDto {
    pub slug: String,
    pub number: f32,
    pub created_at: String,
    #[serde(default)]
    pub pages: Option<Vec<String>>,
}

impl ChapterDto {
    pub fn into_schapter(self, manga_slug: &str) -> SChapter {
        let num_str = format!("{}", self.number);
        let num_clean = num_str.strip_suffix(".0").unwrap_or(&num_str);
        let date_upload =
            DateTime::parse_from_rfc3339(&self.created_at).map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: format!("{manga_slug}/{}", self.slug),
            name: format!("Cap. {num_clean}"),
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: Map::new(),
        }
    }
}

#[derive(Deserialize)]
pub struct ChapterPages {
    pub chapter: ChapterDto,
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => {
            let mut out: String = first.to_uppercase().collect();
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

fn parse_status(text: Option<&str>) -> i32 {
    match text.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("paused") => 6,
        _ => 0,
    }
}
