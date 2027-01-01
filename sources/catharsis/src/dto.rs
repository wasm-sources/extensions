use std::collections::HashSet;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::markdown::MarkdownBuilder;

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    pub data: Vec<MangaDto>,
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub id: i32,
    pub slug: String,
    nombre: String,
    #[serde(default)]
    portada_url: Option<String>,
    #[serde(default)]
    descripcion: Option<String>,
    #[serde(default)]
    estado: Option<String>,
    #[serde(default)]
    tipo: Option<String>,
    #[serde(default)]
    nsfw: bool,
    #[serde(default)]
    nombre_alt_1: Option<String>,
    #[serde(default)]
    nombre_alt_2: Option<String>,
    #[serde(default)]
    alt_titles: Option<Vec<String>>,
    #[serde(default)]
    alternative_names: Option<String>,
    #[serde(default)]
    autor: Option<String>,
    #[serde(default, rename = "author")]
    author_en: Option<String>,
    #[serde(default)]
    artista: Option<String>,
    #[serde(default, rename = "artist")]
    artist_en: Option<String>,
    #[serde(default)]
    anio_lanzamiento: Option<Value>,
    #[serde(default)]
    release_year: Option<Value>,
    #[serde(default, rename = "fk_generos")]
    generos: Vec<MangaGenreDto>,
    #[serde(default, rename = "fk_scans")]
    scan: Option<ScanDto>,
    #[serde(default, rename = "valoracion_promedio")]
    rating_average: Option<String>,
    #[serde(default, rename = "valoracion_total")]
    rating_count: Option<i32>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn scanlator(&self) -> Option<String> {
        self.scan.as_ref().map(|s| s.nombre.clone())
    }

    #[must_use]
    pub(crate) fn is_novel(&self) -> bool {
        self.tipo.as_deref() == Some("novela")
    }

    #[must_use]
    pub(crate) fn to_smanga(
        &self,
        manga_key: String,
        base_url: &str,
        default_type: Option<&str>,
    ) -> SManga {
        let thumbnail_url = self
            .portada_url
            .as_deref()
            .and_then(|raw| resolve_asset_url(base_url, raw));

        let mut genres = Vec::new();
        let mut seen = HashSet::new();
        if let Some(kind) = self.tipo.as_deref().or(default_type) {
            let name = type_name(kind);
            if seen.insert(name.clone()) {
                genres.push(name);
            }
        }
        for entry in &self.generos {
            if seen.insert(entry.genre.nombre.clone()) {
                genres.push(entry.genre.nombre.clone());
            }
        }
        if self.nsfw && seen.insert("+18".to_owned()) {
            genres.push("+18".to_owned());
        }
        let genre = (!genres.is_empty()).then(|| genres.join(", "));

        let rating = self
            .rating_average
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|_| self.rating_count.unwrap_or(0) > 0);
        let year = self
            .anio_lanzamiento
            .as_ref()
            .or(self.release_year.as_ref())
            .and_then(primitive_string)
            .map(|y| format!("Año: {y}"));
        let synopsis = self.descripcion.as_deref().filter(|d| *d != "None");
        let mut alts = Vec::new();
        for value in [
            &self.nombre_alt_1,
            &self.nombre_alt_2,
            &self.alternative_names,
        ]
        .into_iter()
        .flatten()
        {
            alts.push(value.clone());
        }
        if let Some(extra) = &self.alt_titles {
            alts.extend(extra.iter().cloned());
        }

        let mut builder = MarkdownBuilder::new();
        builder
            .rating(rating, 5, self.rating_count)
            .info(year.as_deref())
            .description(synopsis)
            .alt_titles(&alts, "Nombres alternativos");

        let status = match self.estado.as_deref().map(str::to_lowercase).as_deref() {
            Some("curso" | "ongoing") => 1,
            Some("terminado") => 2,
            Some("abandonado") => 5,
            Some("pausado") => 6,
            _ => 0,
        };

        SManga {
            url: manga_key,
            title: Some(self.nombre.trim().to_owned()),
            artist: self.artista.clone().or_else(|| self.artist_en.clone()),
            author: self.autor.clone().or_else(|| self.author_en.clone()),
            description: builder.build(),
            genre,
            status,
            thumbnail_url,
            ..SManga::default()
        }
    }
}

fn resolve_asset_url(base_url: &str, raw: &str) -> Option<String> {
    let base = Url::parse(base_url).ok()?;
    let path = if raw.starts_with('/') {
        raw.to_owned()
    } else {
        format!("/assets/{raw}")
    };
    base.join(&path).ok().map(String::from)
}

fn type_name(tipo: &str) -> String {
    let lower = tipo.to_lowercase();
    if lower == "manwha" {
        return "Manhwa".to_owned();
    }
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn primitive_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaChaptersDto {
    pub capitulos: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaGenreDto {
    #[serde(rename = "generos_id")]
    pub genre: GenreDto,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub id: String,
    pub nombre: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct ScanFilterDto {
    pub id: i32,
    pub nombre: String,
}

#[derive(Deserialize)]
pub(crate) struct ScanDto {
    pub nombre: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub numero: f64,
    #[serde(default)]
    titulo: Option<String>,
    #[serde(default)]
    pub temporada: Option<i32>,
    #[serde(default)]
    pub estado: Option<String>,
    #[serde(default)]
    pub fecha_publicacion: Option<String>,
    #[serde(default)]
    pub date_created: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(
        &self,
        manga_url: &str,
        scanlator: Option<String>,
        date_upload: i64,
    ) -> SChapter {
        let num = format_chapter_number(self.numero);
        let name = self
            .titulo
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .map_or_else(|| format!("Capítulo {num}"), str::to_owned);
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.numero as f32;
        SChapter {
            url: format!("{manga_url}/{num}"),
            name,
            chapter_number,
            scanlator,
            date_upload,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ApiErrorDto {
    #[serde(default)]
    pub code: Option<String>,
}

#[must_use]
pub(crate) fn format_chapter_number(numero: f64) -> String {
    if numero.is_finite() && numero.fract() == 0.0 {
        format!("{numero:.0}")
    } else {
        numero.to_string()
    }
}

#[must_use]
pub(crate) fn parse_iso_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_number_strips_trailing_point_zero() {
        assert_eq!(format_chapter_number(130.0), "130");
        assert_eq!(format_chapter_number(97.5), "97.5");
        assert_eq!(format_chapter_number(0.0), "0");
    }

    #[test]
    fn iso_instant_parses_rfc3339_millis() {
        assert_eq!(
            parse_iso_instant(Some("2026-12-04T15:22:53.645Z")),
            1_796_397_773_645
        );
        assert_eq!(parse_iso_instant(None), 0);
        assert_eq!(parse_iso_instant(Some("not-a-date")), 0);
    }

    #[test]
    fn type_name_fixes_manwha_typo() {
        assert_eq!(type_name("manwha"), "Manhwa");
        assert_eq!(type_name("MANWHA"), "Manhwa");
        assert_eq!(type_name("manga"), "Manga");
    }
}
