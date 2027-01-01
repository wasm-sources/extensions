use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkListDto {
    pub items: Vec<WorkDto>,
    page: i32,
    page_count: i32,
}

impl WorkListDto {
    pub(crate) fn has_next_page(&self) -> bool {
        self.page < self.page_count
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkDto {
    slug: String,
    title: String,
    cover: Option<String>,
    cover_large: Option<String>,
    status: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    author: Option<String>,
    synopsis: Option<String>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

impl WorkDto {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_large.clone().or_else(|| self.cover.clone()),
            description: self.synopsis.clone(),
            author: self
                .author
                .clone()
                .filter(|author| !author.trim().is_empty()),
            genre: Some(self.tags.join(", ")),
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    id: String,
    number: f32,
    title: Option<String>,
    released_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_s_chapter(&self, manga_slug: &str) -> SChapter {
        let number = short_number(self.number);
        let mut name = format!("Capítulo {number}");
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty() && !title.starts_with("Capítulo"))
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!("/chapter/{}/{manga_slug}/{number}", self.id),
            name,
            chapter_number: self.number,
            date_upload: parse_date(self.released_at.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    pub pages: Vec<String>,
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("cancelled") => 5,
        _ => 0,
    }
}

pub(crate) fn short_number(value: f32) -> String {
    let rendered = format!("{value}");
    rendered.strip_suffix(".0").unwrap_or(&rendered).to_owned()
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(value) = raw else {
        return 0;
    };
    if value.contains('T') {
        return chrono::DateTime::parse_from_rfc3339(value)
            .map_or(0, |date| date.timestamp_millis());
    }
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_drop_the_float_suffix() {
        assert_eq!(short_number(199.0), "199");
        assert_eq!(short_number(1.5), "1.5");
        assert_eq!(short_number(0.0), "0");
    }

    #[test]
    fn chapter_urls_and_names_follow_the_site() {
        let chapter = ChapterDto {
            id: "abc".to_owned(),
            number: 12.0,
            title: Some("Capítulo 12".to_owned()),
            released_at: None,
        };
        let converted = chapter.to_s_chapter("obra");
        assert_eq!(converted.url, "/chapter/abc/obra/12");
        assert_eq!(converted.name, "Capítulo 12");

        let chapter = ChapterDto {
            id: "def".to_owned(),
            number: 7.5,
            title: Some("Extra".to_owned()),
            released_at: None,
        };
        assert_eq!(chapter.to_s_chapter("obra").name, "Capítulo 7.5 - Extra");
    }

    #[test]
    fn both_date_formats_are_read() {
        assert_eq!(parse_date(Some("2026-08-06 12:00:00")), 1_786_017_600_000);
        assert_eq!(
            parse_date(Some("2026-08-06T12:00:00.223Z")),
            1_786_017_600_223
        );
        assert_eq!(parse_date(Some("")), 0);
        assert_eq!(parse_date(None), 0);
    }
}
