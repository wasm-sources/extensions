use chrono::DateTime;
use ext_common::api::SChapter;
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub struct ChapterListDto {
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub struct ChapterDto {
    #[serde(rename = "chapterNumber")]
    chapter_number: String,
    title: Option<String>,
    slug: String,
    date: Option<String>,
}

impl ChapterDto {
    pub fn to_schapter(&self, manga_url: &str) -> SChapter {
        let number = self.chapter_number.parse::<f32>().unwrap_or(-1.0);
        let clean_number = if number >= 0.0 {
            format!("{number}")
        } else {
            self.chapter_number.clone()
        };
        let name = match self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            Some(title) if starts_with_chapter(title) => title.to_owned(),
            Some(title) => format!("Chapter {clean_number}: {title}"),
            None => format!("Chapter {clean_number}"),
        };
        let slug = self.slug.strip_prefix("chapter-").unwrap_or(&self.slug);
        let mut memo = Map::new();
        memo.insert("mangaUrl".to_owned(), Value::String(manga_url.to_owned()));
        SChapter {
            url: slug.to_owned(),
            name,
            chapter_number: number,
            scanlator: None,
            date_upload: parse_instant(self.date.as_deref()),
            memo,
        }
    }
}

fn starts_with_chapter(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower.starts_with("chapter") || lower.starts_with("ch.")
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |instant| instant.timestamp_millis())
}

#[derive(Deserialize)]
pub struct ChapterImagesDto {
    pub images: Vec<ImageDto>,
}

#[derive(Deserialize)]
pub struct ImageDto {
    pub filename: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_parse_as_epoch_millis() {
        assert_eq!(
            parse_instant(Some("2026-12-10T00:00:16.000Z")),
            1_796_860_816_000
        );
        assert_eq!(parse_instant(Some("yesterday")), 0);
        assert_eq!(parse_instant(None), 0);
    }

    #[test]
    fn chapter_names_keep_custom_titles() {
        let plain: ChapterDto = serde_json::from_str(
            r#"{"chapterNumber":"58.00","title":null,"slug":"chapter-58","date":null}"#,
        )
        .expect("valid chapter json");
        let named: ChapterDto = serde_json::from_str(
            r#"{"chapterNumber":"3","title":"Tea Time","slug":"chapter-3","date":null}"#,
        )
        .expect("valid chapter json");
        assert_eq!(plain.to_schapter("/m").name, "Chapter 58");
        assert_eq!(plain.to_schapter("/m").url, "58");
        assert_eq!(named.to_schapter("/m").name, "Chapter 3: Tea Time");
    }
}
