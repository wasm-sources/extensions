use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct SeriesListDto {
    #[serde(default)]
    pub series: Vec<SeriesEntryDto>,
    #[serde(rename = "has_more", default)]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct SeriesEntryDto {
    slug: String,
    title: String,
    #[serde(rename = "cover_url")]
    cover_url: String,
}

#[derive(Deserialize)]
pub(crate) struct LatestEntryDto {
    slug: String,
    title: String,
    cover: String,
    #[serde(default)]
    chapters: Vec<NextChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ComicSeriesLd {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    image: String,
    #[serde(rename = "alternateName", default)]
    alternate_name: Vec<String>,
    #[serde(default)]
    author: Option<PersonLd>,
    #[serde(default)]
    illustrator: Option<PersonLd>,
    #[serde(default)]
    genre: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct PersonLd {
    #[serde(default)]
    name: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct NextChapterDto {
    pub number: f64,
    #[serde(default)]
    title: String,
    #[serde(rename = "releaseDate", default)]
    release_date: Option<String>,
    #[serde(rename = "type", default = "normal_type")]
    pub kind: String,
    #[serde(default)]
    pub images: Vec<ImageDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct ImageDto {
    pub order: i64,
    pub url: String,
}

fn normal_type() -> String {
    "NORMAL".to_owned()
}

pub(crate) fn to_absolute_url(base_url: &str, value: &str) -> String {
    if value.starts_with("http") {
        value.to_owned()
    } else if value.starts_with('/') {
        format!("{base_url}{value}")
    } else {
        format!("{base_url}/{value}")
    }
}

impl SeriesEntryDto {
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(to_absolute_url(base_url, &self.cover_url)),
            ..SManga::default()
        }
    }
}

impl LatestEntryDto {
    pub(crate) fn last_release(&self) -> String {
        self.chapters
            .iter()
            .filter_map(|chapter| chapter.release_date.as_deref())
            .max()
            .unwrap_or_default()
            .to_owned()
    }

    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(to_absolute_url(base_url, &self.cover)),
            ..SManga::default()
        }
    }
}

impl ComicSeriesLd {
    pub(crate) fn to_smanga(
        &self,
        base_url: &str,
        type_label: Option<&str>,
        status_label: Option<&str>,
    ) -> SManga {
        let mut genre: Vec<String> = Vec::new();
        if let Some(label) = type_label {
            genre.push(type_label_of(label));
        }
        genre.extend(self.genre.iter().cloned());
        SManga {
            title: Some(self.name.clone()),
            thumbnail_url: Some(to_absolute_url(base_url, &self.image)),
            author: self
                .author
                .as_ref()
                .map(|person| person.name.trim().to_owned())
                .filter(|name| !name.is_empty()),
            artist: self
                .illustrator
                .as_ref()
                .map(|person| person.name.trim().to_owned())
                .filter(|name| !name.is_empty()),
            description: self.description(),
            genre: Some(genre.join(", ")),
            status: parse_status(status_label),
            initialized: true,
            ..SManga::default()
        }
    }

    fn description(&self) -> Option<String> {
        let mut parts = Vec::new();
        let description = self.description.trim();
        if !description.is_empty() {
            parts.push(description.to_owned());
        }
        let alternatives: Vec<&str> = self
            .alternate_name
            .iter()
            .map(String::as_str)
            .filter(|name| !name.trim().is_empty())
            .collect();
        if !alternatives.is_empty() {
            parts.push(format!("Titres alternatifs : {}", alternatives.join(", ")));
        }
        let joined = parts.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

impl NextChapterDto {
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let number = chapter_number_string(self.number);
        let base = format!("Chapitre {number}");
        let clean = self.title.trim();
        let clean_lower = clean.to_lowercase();
        let mut name = if clean.is_empty() || clean == base {
            base
        } else if clean_lower.contains("chapitre") || clean_lower.contains("chapter") {
            clean.to_owned()
        } else {
            format!("{base} : {clean}")
        };
        if self.kind.eq_ignore_ascii_case("PREMIUM") {
            name = format!("🔒 {name}");
        }
        SChapter {
            url: format!("/read/{manga_slug}/{number}"),
            name,
            chapter_number: number_of(self.number),
            scanlator: Some("Rimu Scans".to_owned()),
            date_upload: parse_instant(self.release_date.as_deref()),
            ..SChapter::default()
        }
    }
}

fn chapter_number_string(number: f64) -> String {
    let text = format!("{number}");
    let text = if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    };
    text.split_once(".0")
        .map_or_else(|| text.clone(), |(head, _)| head.to_owned())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn number_of(number: f64) -> f32 {
    number as f32
}

fn type_label_of(label: &str) -> String {
    match label.to_lowercase().as_str() {
        "webtoon" | "manhwa" => "Manhwa".to_owned(),
        "manhua" => "Manhua".to_owned(),
        "manga" => "Manga".to_owned(),
        _ => label.to_owned(),
    }
}

fn parse_status(label: Option<&str>) -> i32 {
    match label.map(str::to_lowercase).as_deref() {
        Some("en cours" | "ongoing") => 1,
        Some("terminé" | "termine" | "completed") => 2,
        Some("en pause" | "hiatus" | "on hiatus") => 3,
        Some("annulé" | "annule" | "abandonné" | "abandonne" | "cancelled") => 4,
        _ => 0,
    }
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
    fn chapter_numbers_drop_the_trailing_zero_like_kotlin() {
        assert_eq!(chapter_number_string(2000.0), "2000");
        assert_eq!(chapter_number_string(12.5), "12.5");
        assert_eq!(chapter_number_string(12.05), "12");
        assert_eq!(chapter_number_string(0.0), "0");
    }

    #[test]
    fn chapter_names_follow_the_kotlin_prefix_rules() {
        let chapter = |title: &str, kind: &str| {
            let json = format!(r#"{{"number":7,"title":"{title}","type":"{kind}"}}"#);
            serde_json::from_str::<NextChapterDto>(&json)
                .unwrap()
                .to_schapter("slug")
        };
        assert_eq!(chapter("", "NORMAL").name, "Chapitre 7");
        assert_eq!(chapter("Chapitre 7", "NORMAL").name, "Chapitre 7");
        assert_eq!(chapter("Le début", "NORMAL").name, "Chapitre 7 : Le début");
        assert_eq!(chapter("Chapter 7", "NORMAL").name, "Chapter 7");
        assert_eq!(
            chapter("Le début", "premium").name,
            "🔒 Chapitre 7 : Le début"
        );
        assert_eq!(chapter("Le début", "NORMAL").url, "/read/slug/7");
    }

    #[test]
    fn absolute_urls_respect_the_prefix_rules() {
        assert_eq!(
            to_absolute_url("https://a.b", "https://c.d/x"),
            "https://c.d/x"
        );
        assert_eq!(to_absolute_url("https://a.b", "/x"), "https://a.b/x");
        assert_eq!(to_absolute_url("https://a.b", "x"), "https://a.b/x");
    }

    #[test]
    fn status_labels_are_matched_case_insensitively() {
        assert_eq!(parse_status(Some("En cours")), 1);
        assert_eq!(parse_status(Some("Terminé")), 2);
        assert_eq!(parse_status(Some("En pause")), 3);
        assert_eq!(parse_status(Some("Annulé")), 4);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn descriptions_append_the_alternative_titles() {
        let ld = ComicSeriesLd {
            name: "T".to_owned(),
            description: "  Desc.  ".to_owned(),
            image: String::new(),
            alternate_name: vec!["Alt".to_owned(), " ".to_owned()],
            author: None,
            illustrator: None,
            genre: Vec::new(),
        };
        assert_eq!(
            ld.description().as_deref(),
            Some("Desc.\n\nTitres alternatifs : Alt")
        );
    }
}
