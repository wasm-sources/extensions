use ext_common::api::SManga;

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PagedManga {
    pub current_page: i64,
    pub items: Vec<Manga>,
    pub total_pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    pub artists: Option<String>,
    pub authors: Option<String>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    pub cover: String,
    #[serde(default)]
    pub description: String,
    pub genres: Option<String>,
    #[serde(rename = "m_status")]
    pub m_status: i64,
    pub name: String,
    #[serde(rename = "other_name")]
    pub other_name: Option<String>,
    pub slug: String,
}

impl Manga {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.cover.clone()),
            artist: self.artists.clone(),
            author: self.authors.clone(),
            alt_titles: self.other_name.iter().cloned().collect(),
            description: Some(html_text(&self.description)),
            genres: self.genres.as_deref().map_or_else(Vec::new, split_genres),
            status: status(self.m_status),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListPagedManga {
    pub current_page: i64,
    pub items: Vec<MangaEntry>,
    pub total_pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct MangaEntry {
    pub artists: Option<String>,
    pub authors: Option<String>,
    pub cover: String,
    #[serde(default)]
    pub description: String,
    pub genres: Option<Vec<String>>,
    #[serde(rename = "m_status")]
    pub m_status: i64,
    pub name: String,
    #[serde(rename = "other_name")]
    pub other_name: Option<String>,
    pub slug: String,
}

impl MangaEntry {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.cover.clone()),
            artist: self.artists.clone(),
            author: self.authors.clone(),
            alt_titles: self.other_name.iter().cloned().collect(),
            description: Some(html_text(&self.description)),
            genres: self.genres.as_deref().map_or_else(Vec::new, trim_genres),
            status: status(self.m_status),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    #[serde(rename = "chapter")]
    pub number: f64,
    pub id: i64,
    #[serde(rename = "last_update")]
    pub last_update: Option<String>,
    pub name: Option<String>,
}

impl Chapter {
    pub(crate) fn chapter_name(&self) -> String {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(|| format!("Chapter {}", double(self.number)), str::to_owned)
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterContent {
    #[serde(default)]
    pub content: String,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub name: String,
}

fn html_text(raw: &str) -> String {
    ext_common::markdown::html_to_markdown(raw, crate::BASE_URL, false)
}

pub(crate) fn double(value: f64) -> String {
    if value.fract() == 0.0 && value.is_finite() {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn status(m_status: i64) -> i32 {
    if m_status == 1 { 2 } else { 1 }
}

fn split_genres(raw: &str) -> Vec<String> {
    trim_genres(&raw.split(',').map(str::to_owned).collect::<Vec<_>>())
}

fn trim_genres(genres: &[String]) -> Vec<String> {
    genres.iter().map(|genre| genre.trim().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_paragraphs_become_markdown() {
        assert_eq!(
            html_text("<p>first</p><p>second<br>third</p>"),
            "first\n\nsecond\nthird"
        );
        assert_eq!(html_text("plain &amp; simple"), "plain & simple");
    }

    #[test]
    fn descriptions_keep_emphasis() {
        assert_eq!(
            html_text("First line\nand <b>second</b>  "),
            "First line and **second**"
        );
    }

    #[test]
    fn chapter_names_default_to_the_kotlin_double_text() {
        let named = Chapter {
            number: 12.0,
            id: 1,
            last_update: None,
            name: Some("  ".to_owned()),
        };
        assert_eq!(named.chapter_name(), "Chapter 12.0");
        let unnamed = Chapter {
            number: 1201.5,
            id: 2,
            last_update: None,
            name: Some("Prologue".to_owned()),
        };
        assert_eq!(unnamed.chapter_name(), "Prologue");
        assert_eq!(double(1201.0), "1201.0");
        assert_eq!(double(0.5), "0.5");
    }

    #[test]
    fn genres_are_trimmed() {
        assert_eq!(
            split_genres("Action, Drama ,Romance"),
            ["Action", "Drama", "Romance"]
        );
        assert_eq!(
            trim_genres(&["Action".to_owned(), " Drama".to_owned()]),
            ["Action", "Drama"]
        );
    }

    #[test]
    fn completed_status_maps_to_the_completed_constant() {
        assert_eq!(status(1), 2);
        assert_eq!(status(2), 1);
    }
}
