use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Series {
    id: i64,
    title: String,
    description: String,
    #[serde(rename = "cover_image")]
    cover_image: String,
    genre: Option<String>,
    #[serde(rename = "series_type")]
    kind: String,
    status: String,
}

impl Series {
    pub(crate) fn to_s_manga(&self, base_url: &str) -> SManga {
        let mut genres = vec![self.kind.clone()];
        if let Some(genre) = &self.genre {
            genres.extend(genre.split(',').map(str::to_owned));
        }
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            description: Some(self.description.clone()),
            thumbnail_url: Some(if self.cover_image.starts_with('/') {
                format!("{base_url}{}", self.cover_image)
            } else {
                self.cover_image.clone()
            }),
            genre: Some(genres.join(", ")),
            status: match self.status.to_lowercase().as_str() {
                "en emisión" => 1,
                "finalizado" => 2,
                _ => 0,
            },
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    id: i64,
    #[serde(rename = "series_id")]
    series_id: i32,
    #[serde(rename = "chapter_number")]
    number: i32,
    #[serde(rename = "is_unlocked")]
    is_unlocked: bool,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
}

impl Chapter {
    pub(crate) fn to_s_chapter(&self, show_paid: bool) -> Option<SChapter> {
        if !self.is_unlocked && !show_paid {
            return None;
        }
        let mut name = format!("Capítulo {}", self.number);
        if !self.is_unlocked {
            name.push_str(" \u{1f512}");
        }
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.number as f32;
        Some(SChapter {
            url: format!("{}/{}", self.series_id, self.id),
            name,
            chapter_number,
            date_upload: self.created_at.as_deref().map_or(0, parse_instant),
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct Pages {
    pub pages: Vec<String>,
}

fn parse_instant(created_at: &str) -> i64 {
    let trimmed = created_at.trim_end_matches('Z');
    chrono::DateTime::parse_from_rfc3339(&format!("{trimmed}Z"))
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genres_are_joined_with_the_original_leading_spaces() {
        let series = Series {
            id: 33,
            title: "t".to_owned(),
            description: "d".to_owned(),
            cover_image: "/series/33/cover".to_owned(),
            genre: Some("Acción, Fantasía, Apocalipsis, Sistema".to_owned()),
            kind: "manhua".to_owned(),
            status: "En emisión".to_owned(),
        };
        let manga = series.to_s_manga("https://example.test");
        assert_eq!(
            manga.genre.as_deref(),
            Some("manhua, Acción,  Fantasía,  Apocalipsis,  Sistema")
        );
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://example.test/series/33/cover")
        );
        assert_eq!(manga.status, 1);
    }

    #[test]
    fn locked_chapters_are_hidden_unless_requested() {
        let chapter = Chapter {
            id: 2324,
            series_id: 33,
            number: 1,
            is_unlocked: false,
            created_at: Some("2026-10-21T02:48:42.121986".to_owned()),
        };
        assert!(chapter.to_s_chapter(false).is_none());
        let shown = chapter.to_s_chapter(true).unwrap();
        assert_eq!(shown.url, "33/2324");
        assert_eq!(shown.name, "Capítulo 1 \u{1f512}");
        assert_eq!(shown.date_upload, 1_792_550_922_121);
    }

    #[test]
    fn instants_keep_their_fraction_and_replace_the_zone() {
        assert_eq!(
            parse_instant("2026-10-21T02:48:42.121986"),
            1_792_550_922_121
        );
        assert_eq!(parse_instant("2026-10-21T02:48:42Z"), 1_792_550_922_000);
        assert_eq!(parse_instant("garbage"), 0);
    }
}
