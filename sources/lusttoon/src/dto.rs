use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize, Default)]
pub struct SearchResponseDto {
    #[serde(default)]
    data: Vec<SearchItemDto>,
    #[serde(default)]
    meta: Option<MetaDto>,
}

#[derive(Deserialize)]
pub struct MetaDto {
    #[serde(rename = "current_page")]
    current_page: i32,
    #[serde(rename = "last_page")]
    last_page: i32,
}

#[derive(Deserialize, Default)]
pub struct SearchItemDto {
    name: Option<String>,
    pub slug: Option<String>,
    #[serde(rename = "urlImg")]
    url_img: Option<String>,
}

#[derive(Deserialize)]
pub struct HomeDto {
    #[serde(default)]
    comics: Option<Vec<SearchItemDto>>,
}

#[derive(Deserialize)]
pub struct SerieDto {
    pub name: Option<String>,
    pub slug: Option<String>,
    #[serde(rename = "urlImg")]
    url_img: Option<String>,
    sinopsis: Option<String>,
    state: Option<StateDto>,
    genders: Option<Vec<GenreDto>>,
    #[serde(default)]
    pub chapters: Option<Vec<ChapterDto>>,
}

#[derive(Deserialize)]
pub struct StateDto {
    estado: String,
}

#[derive(Deserialize)]
pub struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
pub struct ChapterDto {
    pub slug: Option<String>,
    num: Option<f32>,
    name: Option<String>,
    #[serde(rename = "createdAt")]
    created_at: Option<String>,
}

#[derive(Deserialize)]
pub struct PagechesDto {
    #[serde(rename = "urlImg")]
    pub url_img: Option<String>,
}

fn https(url: &str) -> String {
    url.replace("http://", "https://")
}

pub fn parse_status(state: Option<&StateDto>) -> i32 {
    match state.map(|state| state.estado.to_lowercase()).as_deref() {
        Some("en emision" | "ongoing") => 1,
        Some("completado" | "finalizado" | "completed") => 2,
        Some("cancelado" | "cancelled") => 4,
        Some("pausado" | "hiatus" | "paused") => 3,
        _ => 0,
    }
}

impl SearchResponseDto {
    pub fn mangas(&self) -> Vec<SManga> {
        self.data
            .iter()
            .filter(|item| item.slug.is_some())
            .map(SearchItemDto::to_smanga)
            .collect()
    }

    #[must_use]
    pub fn has_next(&self) -> bool {
        let current = self.meta.as_ref().map_or(1, |meta| meta.current_page);
        let last = self.meta.as_ref().map_or(1, |meta| meta.last_page);
        current < last
    }
}

impl SearchItemDto {
    pub fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.name.clone().unwrap_or_default()),
            url: format!("/comic/{}", self.slug.as_deref().unwrap_or_default()),
            thumbnail_url: self.url_img.as_deref().map(https),
            ..SManga::default()
        }
    }
}

impl HomeDto {
    pub fn mangas(&self) -> Vec<SManga> {
        self.comics
            .iter()
            .flatten()
            .filter(|item| item.slug.is_some())
            .map(SearchItemDto::to_smanga)
            .collect()
    }
}

impl SerieDto {
    pub fn to_smanga(&self) -> SManga {
        let genre = self
            .genders
            .as_ref()
            .map(|genders| {
                genders
                    .iter()
                    .map(|genre| genre.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|genre| !genre.is_empty());
        SManga {
            title: Some(self.name.clone().unwrap_or_default()),
            url: format!("/comic/{}", self.slug.as_deref().unwrap_or("null")),
            thumbnail_url: self.url_img.as_deref().map(https),
            description: self.sinopsis.clone(),
            genre,
            status: parse_status(self.state.as_ref()),
            initialized: true,
            ..SManga::default()
        }
    }

    pub fn chapters(&self, manga_slug: &str) -> Vec<SChapter> {
        self.chapters.as_ref().map_or_else(Vec::new, |chapters| {
            chapters
                .iter()
                .filter(|chapter| chapter.slug.is_some())
                .map(|chapter| chapter.to_schapter(manga_slug))
                .collect()
        })
    }
}

impl ChapterDto {
    pub fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let slug = self.slug.as_deref().unwrap_or_default();
        let name = match self.name.as_deref() {
            Some(name) if !name.trim().is_empty() && name.chars().any(|c| c.is_ascii_digit()) => {
                name.to_owned()
            }
            _ => format!("Chapter {}", self.num.map_or_else(String::new, number_text))
                .trim()
                .to_owned(),
        };
        SChapter {
            url: format!("/comic/{manga_slug}/{slug}"),
            name,
            chapter_number: self.num.unwrap_or(-1.0),
            date_upload: parse_instant(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

fn number_text(number: f32) -> String {
    let text = format!("{number}");
    let text = if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    };
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn parse_instant(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_fall_back_to_the_number_without_its_trailing_zero() {
        let chapter = |name: Option<&str>, num: Option<f32>| {
            ChapterDto {
                slug: Some("chapter-31".to_owned()),
                num,
                name: name.map(str::to_owned),
                created_at: None,
            }
            .to_schapter("manga")
        };
        assert_eq!(chapter(None, Some(31.0)).name, "Chapter 31");
        assert_eq!(
            chapter(Some("Season One Finale"), Some(31.0)).name,
            "Chapter 31"
        );
        assert_eq!(chapter(Some("Chapter 31"), Some(31.0)).name, "Chapter 31");
        assert_eq!(
            chapter(Some("Ch 12.5 extra"), Some(12.5)).name,
            "Ch 12.5 extra"
        );
        assert_eq!(chapter(None, None).name, "Chapter");
        assert_eq!(chapter(None, Some(12.5)).name, "Chapter 12.5");
        assert_eq!(chapter(None, Some(31.0)).url, "/comic/manga/chapter-31");
    }

    #[test]
    fn search_responses_report_pagination_from_meta() {
        let response: SearchResponseDto = serde_json::from_str(
            r#"{"data":[{"name":"A","slug":"a"},{"name":"B"}],"meta":{"current_page":1,"last_page":3}}"#,
        )
        .unwrap();
        assert_eq!(response.mangas().len(), 1);
        assert!(response.has_next());
        let response: SearchResponseDto = serde_json::from_str(r#"{"data":[]}"#).unwrap();
        assert!(!response.has_next());
    }

    #[test]
    fn search_items_upgrade_insecure_covers() {
        let item: SearchItemDto =
            serde_json::from_str(r#"{"name":"A","slug":"a","urlImg":"http://x/a.jpg"}"#).unwrap();
        let manga = item.to_smanga();
        assert_eq!(manga.url, "/comic/a");
        assert_eq!(manga.thumbnail_url.as_deref(), Some("https://x/a.jpg"));
    }

    #[test]
    fn serie_status_labels_map_to_the_manga_constants() {
        assert_eq!(parse_status(None), 0);
        let state = |label: &str| StateDto {
            estado: label.to_owned(),
        };
        assert_eq!(parse_status(Some(&state("En emision"))), 1);
        assert_eq!(parse_status(Some(&state("Completado"))), 2);
        assert_eq!(parse_status(Some(&state("Pausado"))), 3);
        assert_eq!(parse_status(Some(&state("Cancelado"))), 4);
    }
}
