use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowseResponse {
    pub data: Vec<BrowseManga>,
    pub total_pages: i32,
}

impl BrowseResponse {
    pub(crate) fn has_next_page(&self, page: i32) -> bool {
        page < self.total_pages
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowseManga {
    pub slug: String,
    pub title: String,
    pub cover_url: String,
}

impl BrowseManga {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover_url.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetails {
    pub title: String,
    pub cover_url: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

impl MangaDetails {
    pub(crate) fn to_smanga(&self, slug: &str) -> SManga {
        let mut genres = self.genres.clone();
        if let Some(kind) = &self.kind {
            genres.push(kind.clone());
        }
        SManga {
            url: slug.to_owned(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover_url.clone()),
            description: self.description.clone(),
            author: self.author.clone(),
            artist: self.artist.clone(),
            genres,
            status: status_value(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterListResponse {
    pub chapters: Vec<ChapterDto>,
    pub total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub chapter_number: f64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, slug: &str, date_upload: i64) -> SChapter {
        let number = number_text(self.chapter_number);
        let mut name = format!("Chapter {number}");
        if let Some(title) = &self.title {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!("/manga/{slug}/chapter-{number}"),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number,
            )),
            chapter_number: to_f32(self.chapter_number),
            date_upload,
            ..SChapter::default()
        }
    }
}

fn status_value(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 3,
        _ => 0,
    }
}

fn number_text(value: f64) -> String {
    let text = format!("{value}");
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn to_f32(value: f64) -> f32 {
    value as f32
}

#[derive(Deserialize)]
pub(crate) struct ChapterImages {
    pub images: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_drop_a_trailing_zero_fraction() {
        assert_eq!(number_text(1265.0), "1265");
        assert_eq!(number_text(1265.5), "1265.5");
        assert_eq!(number_text(0.0), "0");
    }

    #[test]
    fn chapter_urls_and_names_follow_the_number() {
        let chapter = ChapterDto {
            chapter_number: 1265.0,
            title: None,
            created_at: None,
        };
        let converted = chapter.to_schapter("god-of-martial-arts", 0);
        assert_eq!(converted.url, "/manga/god-of-martial-arts/chapter-1265");
        assert_eq!(converted.name, "Chapter 1265");
    }

    #[test]
    fn chapter_titles_are_appended_when_present() {
        let chapter = ChapterDto {
            chapter_number: 1.5,
            title: Some("Extra".to_owned()),
            created_at: None,
        };
        let converted = chapter.to_schapter("slug", 0);
        assert_eq!(converted.url, "/manga/slug/chapter-1.5");
        assert_eq!(converted.name, "Chapter 1.5 - Extra");
    }

    #[test]
    fn statuses_map_to_the_source_values() {
        let details = |status: Option<&str>| MangaDetails {
            title: "t".to_owned(),
            cover_url: "c".to_owned(),
            description: None,
            genres: Vec::new(),
            author: None,
            artist: None,
            status: status.map(str::to_owned),
            kind: None,
        };
        assert_eq!(details(Some("Ongoing")).to_smanga("s").status, 1);
        assert_eq!(details(Some("Completed")).to_smanga("s").status, 2);
        assert_eq!(details(Some("Hiatus")).to_smanga("s").status, 3);
        assert_eq!(details(Some("other")).to_smanga("s").status, 0);
        assert_eq!(details(None).to_smanga("s").status, 0);
    }

    #[test]
    fn genres_append_the_type() {
        let details = MangaDetails {
            title: "t".to_owned(),
            cover_url: "c".to_owned(),
            description: None,
            genres: vec!["Action".to_owned(), "Drama".to_owned()],
            author: None,
            artist: None,
            status: None,
            kind: Some("Manhua".to_owned()),
        };
        assert_eq!(details.to_smanga("s").genres, ["Action", "Drama", "Manhua"]);
    }

    #[test]
    fn next_page_is_strictly_before_the_total() {
        let response = |total_pages| BrowseResponse {
            data: Vec::new(),
            total_pages,
        };
        assert!(response(3).has_next_page(2));
        assert!(!response(2).has_next_page(2));
        assert!(!response(1).has_next_page(1));
    }
}
