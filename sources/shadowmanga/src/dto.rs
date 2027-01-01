use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

fn one() -> i32 {
    1
}

#[derive(Deserialize)]
pub(crate) struct SeriesWrapper {
    pub series: Vec<Series>,
}

#[derive(Deserialize)]
pub(crate) struct RecentChaptersResponse {
    #[serde(default)]
    pub items: Vec<RecentChapterItem>,
    #[serde(default = "one")]
    pub page: i32,
    #[serde(default = "one", rename = "totalPages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct RecentChapterItem {
    pub serie: Series,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    pub id: i32,
    #[serde(rename = "titulo")]
    pub title: String,
    #[serde(default, rename = "portadaUrl")]
    thumbnail_url: Option<String>,
    #[serde(default)]
    descripcion: Option<String>,
    #[serde(default)]
    autor: Option<String>,
    #[serde(default)]
    generos: Option<String>,
    #[serde(default)]
    estado: Option<String>,
    #[serde(default, rename = "capitulos")]
    pub chapters: Vec<Chapter>,
}

impl Series {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail_url.clone(),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_smanga_details(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail_url.clone(),
            description: self.descripcion.clone(),
            author: self.autor.clone(),
            genre: self.generos.as_deref().map(join_genres),
            status: parse_status(self.estado.as_deref()),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn genre_list(&self) -> Vec<&str> {
        split_genres(self.generos.as_deref().unwrap_or_default())
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    id: i32,
    #[serde(rename = "numeroCapitulo")]
    pub number: f32,
    #[serde(default)]
    titulo: Option<String>,
    #[serde(default, rename = "fechaSubida")]
    upload_date: Option<String>,
}

impl Chapter {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_id: i32) -> SChapter {
        let mut name = format!("Cap. {}", format_number(self.number));
        if let Some(title) = &self.titulo {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!("{manga_id}/{}", self.id),
            name,
            date_upload: parse_instant(self.upload_date.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesWrapper {
    pub paginas: Vec<String>,
}

fn split_genres(raw: &str) -> Vec<&str> {
    raw.split(',').map(str::trim).collect()
}

fn join_genres(raw: &str) -> String {
    split_genres(raw).join(", ")
}

fn parse_status(raw: Option<&str>) -> i32 {
    match raw.map(str::to_lowercase).as_deref() {
        Some("en curso") => 1,
        Some("completado") => 2,
        Some("pausada") => 6,
        _ => 0,
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn format_number(number: f32) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_drop_a_trailing_point_zero() {
        assert_eq!(format_number(6.0), "6");
        assert_eq!(format_number(80.0), "80");
        assert_eq!(format_number(97.5), "97.5");
    }

    #[test]
    fn status_words_map_to_smanga_constants() {
        assert_eq!(parse_status(Some("En curso")), 1);
        assert_eq!(parse_status(Some("Completado")), 2);
        assert_eq!(parse_status(Some("Pausada")), 6);
        assert_eq!(parse_status(Some("otro")), 0);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn genres_are_split_trimmed_and_rejoined() {
        assert_eq!(
            join_genres("Acción, Drama , Comedia"),
            "Acción, Drama, Comedia"
        );
        assert_eq!(split_genres("Romance, Drama"), vec!["Romance", "Drama"]);
    }

    #[test]
    fn instants_parse_to_milliseconds() {
        assert_eq!(
            parse_instant(Some("2026-11-02T08:54:03.112586Z")),
            1_793_609_643_112
        );
        assert_eq!(parse_instant(Some("nope")), 0);
        assert_eq!(parse_instant(None), 0);
    }
}
