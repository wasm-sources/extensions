use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    pub data: Vec<SearchComic>,
}

#[derive(Deserialize)]
pub(crate) struct SearchComic {
    slug: String,
    title: String,
    thumbnail: String,
    author: Option<String>,
}

impl SearchComic {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.thumbnail.clone()),
            author: self.author.clone(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterPayload {
    #[serde(default)]
    uploader_names: std::collections::HashMap<String, String>,
    fallback_uploader_name: Option<String>,
    chapters: Vec<ChapterDto>,
    raw_chapters: Vec<ChapterDto>,
}

impl ChapterPayload {
    pub(crate) fn to_s_chapters(&self, slug: &str) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = self
            .chapters
            .iter()
            .map(|chapter| chapter.to_s_chapter(slug, "VietSub", false, self))
            .collect();
        chapters.extend(
            self.raw_chapters
                .iter()
                .map(|chapter| chapter.to_s_chapter(slug, "Raw", true, self)),
        );
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        chapters
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    uploader_id: Option<String>,
    #[serde(rename = "_count")]
    count: Option<ChapterCount>,
    chapter_number: f64,
    title: Option<String>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct ChapterCount {
    views: Option<i64>,
}
impl ChapterDto {
    fn to_s_chapter(
        &self,
        slug: &str,
        language: &str,
        raw: bool,
        payload: &ChapterPayload,
    ) -> SChapter {
        let number = number_text(self.chapter_number);
        let mode = if raw { "?mode=raw" } else { "" };
        let mut name = format!("Ch. {number} ({language})");
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!("{slug}/{number}{mode}"),
            name,
            number: Some(number),
            scanlators: vec![
                self.uploader_id
                    .as_ref()
                    .and_then(|id| payload.uploader_names.get(id))
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| {
                        payload
                            .fallback_uploader_name
                            .as_ref()
                            .filter(|v| !v.trim().is_empty())
                    })
                    .map_or_else(|| language.to_owned(), Clone::clone),
            ],
            stats: ext_common::api::ChapterStats {
                views: self.count.as_ref().and_then(|c| c.views),
                likes: None,
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter_number field requires f32 alongside the full precision number"
            )]
            chapter_number: self.chapter_number as f32,
            scanlator: Some(language.to_owned()),
            date_upload: self.created_at.as_deref().map_or(0, super::parse_instant),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

pub(crate) fn number_text(chapter_number: f64) -> String {
    let text = format!("{chapter_number}");
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderPayload {
    pub chapter: ReaderChapter,
    pub encrypted_map: Option<String>,
    pub map_nonce: Option<String>,
}

impl ReaderPayload {
    pub(crate) const ROWS: u32 = 8;
    pub(crate) const COLS: u32 = 8;
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapter {
    pub pages: Vec<ReaderPage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderPage {
    pub image_url: String,
    pub page_order: i32,
    #[serde(default)]
    pub is_scrambled: bool,
    pub scramble_rows: Option<u32>,
    pub scramble_cols: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_drop_the_kotlin_trailing_zero() {
        assert_eq!(number_text(263.0), "263");
        assert_eq!(number_text(12.5), "12.5");
    }

    #[test]
    fn chapters_put_viet_sub_before_raw_and_sort_descending() {
        let payload = ChapterPayload {
            uploader_names: std::collections::HashMap::default(),
            fallback_uploader_name: None,
            chapters: vec![
                ChapterDto {
                    chapter_number: 2.0,
                    title: Some("Two".to_owned()),
                    created_at: None,
                    uploader_id: None,
                    count: None,
                },
                ChapterDto {
                    chapter_number: 3.0,
                    title: None,
                    created_at: None,
                    uploader_id: None,
                    count: None,
                },
            ],
            raw_chapters: vec![ChapterDto {
                chapter_number: 3.0,
                title: Some("Three".to_owned()),
                created_at: None,
                uploader_id: None,
                count: None,
            }],
        };
        let chapters = payload.to_s_chapters("slug");
        let urls: Vec<&str> = chapters
            .iter()
            .map(|chapter| chapter.url.as_str())
            .collect();
        assert_eq!(urls, vec!["slug/3", "slug/3?mode=raw", "slug/2"]);
        assert_eq!(chapters.first().unwrap().name, "Ch. 3 (VietSub)");
        assert_eq!(chapters.get(1).unwrap().name, "Ch. 3 (Raw) - Three");
        assert_eq!(chapters.get(1).unwrap().scanlator.as_deref(), Some("Raw"));
    }
}
