use chrono::DateTime;
use ext_common::api::SChapter;
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterListDto {
    language: String,
    series_slug: String,
    chapters: Vec<ChapterDto>,
}

impl ChapterListDto {
    pub(crate) fn to_schapters(&self, lang: &str, chapter_label: &str) -> Vec<SChapter> {
        if self.language != lang {
            return Vec::new();
        }
        self.chapters
            .iter()
            .filter(|ch| ch.can_read)
            .map(|ch| ch.to_schapter(&self.series_slug, chapter_label))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    number: f64,
    title: Option<String>,
    published_at: Option<String>,
    can_read: bool,
    #[serde(default)]
    groups: Vec<GroupDto>,
}

impl ChapterDto {
    fn to_schapter(&self, series_slug: &str, chapter_label: &str) -> SChapter {
        let num_str = chapter_number_string(self.number);
        let name = match self.title.as_deref() {
            Some(title) => format!("{chapter_label} {num_str}: {title}"),
            None => format!("{chapter_label} {num_str}"),
        };
        let date_upload = self
            .published_at
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter chapter_number is f32 in the protocol"
        )]
        let chapter_number = self.number as f32;
        SChapter {
            url: format!("{series_slug}/chapter-{num_str}"),
            name,
            chapter_number,
            number: Some(num_str),
            scanlators: self.groups.iter().map(|g| g.name.clone()).collect(),
            date_upload,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct GroupDto {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    pub(crate) pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub(crate) url: String,
}
