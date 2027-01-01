use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub chapters: Vec<ChapterDto>,
    #[serde(rename = "has_more")]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i64,
    title: String,
    #[serde(default)]
    date: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_id: &str) -> ext_common::api::SChapter {
        crate::parse::to_schapter(manga_id, self.id, &self.title, self.date.as_deref())
    }
}
