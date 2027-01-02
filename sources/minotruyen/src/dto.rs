use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

const IBYTE_AD_MARKER: &str = "-ad-";
const IBYTE_LP_MARKER: &str = "-lp-";
const IBYTE_THUMBNAIL_SUFFIX: &str = "~tplv-375lmtcpo0-resize:200:200.webp";

#[must_use]
pub(crate) fn resolve_thumbnail_url(url: Option<&str>, base_url: &str) -> Option<String> {
    let raw = url.map(str::trim).filter(|url| !url.is_empty())?;
    let normalized = if let Some(rest) = raw.strip_prefix("//") {
        format!("https://{rest}")
    } else if raw.starts_with('/') {
        format!("{base_url}{raw}")
    } else {
        raw.to_owned()
    };
    let Ok(parsed) = url::Url::parse(&normalized) else {
        return Some(normalized);
    };
    let host = parsed.host_str().unwrap_or_default();
    if !host.to_lowercase().contains("ibyteimg.com")
        || parsed.path().to_lowercase().contains("~tplv-")
        || !parsed.path().starts_with("/obj/")
    {
        return Some(normalized);
    }
    let host = host.replace(IBYTE_AD_MARKER, IBYTE_LP_MARKER);
    let object_path = parsed
        .path()
        .strip_prefix("/obj/")
        .unwrap_or_else(|| parsed.path());
    Some(format!(
        "https://{host}/{object_path}{IBYTE_THUMBNAIL_SUFFIX}"
    ))
}

#[derive(Deserialize)]
pub(crate) struct BooksResponse {
    meta: ResponseMeta,
    data: BooksData,
}

#[derive(Deserialize)]
pub(crate) struct ResponseMeta {
    #[serde(rename = "pageCount")]
    page_count: i32,
}

#[derive(Deserialize)]
pub(crate) struct BooksData {
    books: Vec<Book>,
}

impl BooksResponse {
    #[must_use]
    pub(crate) fn to_mangas(&self, base_url: &str) -> Vec<SManga> {
        self.data
            .books
            .iter()
            .map(|book| book.to_smanga(base_url))
            .collect()
    }

    #[must_use]
    pub(crate) fn has_next_page(&self, page: i32) -> bool {
        page < self.meta.page_count
    }
}

#[derive(Deserialize)]
pub(crate) struct Book {
    #[serde(rename = "bookId")]
    id: i32,
    info: BookInfo,
    #[serde(default)]
    cover: Option<Cover>,
}

impl Book {
    #[must_use]
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: format!("/books/{}", self.id),
            title: Some(self.info.title.trim().to_owned()),
            thumbnail_url: resolve_thumbnail_url(
                self.cover.as_ref().map(|cover| cover.image_url.as_str()),
                base_url,
            ),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct BookInfo {
    title: String,
}

#[derive(Deserialize)]
pub(crate) struct Cover {
    #[serde(rename = "imageUrl")]
    image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct BookDetailResponse {
    data: BookDetailData,
}

#[derive(Deserialize)]
pub(crate) struct BookDetailData {
    book: BookDetail,
}

#[derive(Deserialize)]
pub(crate) struct BookDetail {
    #[serde(rename = "altInfo", default)]
    alt_info: Vec<AltInfo>,
    #[serde(rename = "_count")]
    count: Option<Counts>,
    #[serde(rename = "postedBy")]
    posted_by: Option<Poster>,
    #[serde(rename = "isAdult", default)]
    adult: bool,
    #[serde(rename = "bookId")]
    id: i32,
    info: BookInfo,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    cover: Option<Cover>,
    #[serde(default)]
    authors: Vec<Author>,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Deserialize)]
struct AltInfo {
    title: Option<String>,
}
#[derive(Deserialize)]
struct Counts {
    views: Option<i64>,
    followers: Option<i64>,
    chapters: Option<i32>,
}
#[derive(Deserialize)]
struct Poster {
    name: Option<String>,
    team: Option<Team>,
}
#[derive(Deserialize)]
struct Team {
    team: Option<AuthorInfo>,
}
impl Poster {
    fn team_name(&self) -> Option<String> {
        self.team
            .as_ref()
            .and_then(|t| t.team.as_ref())
            .and_then(|t| t.name.as_ref())
            .or(self.name.as_ref())
            .map(|s| s.trim().to_owned())
    }
}

impl BookDetailResponse {
    #[must_use]
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let book = &self.data.book;
        let mut seen = std::collections::HashSet::new();
        let count = book.count.as_ref();
        let genres: Vec<_> = book.tags.iter().map(|t| t.name.clone()).collect();
        SManga {
            url: format!("/books/{}", book.id),
            title: Some(book.info.title.trim().to_owned()),
            thumbnail_url: resolve_thumbnail_url(
                book.cover.as_ref().map(|cover| cover.image_url.as_str()),
                base_url,
            ),
            author: Some(
                book.authors
                    .iter()
                    .filter_map(|author| author.author.as_ref())
                    .filter_map(|author| author.name.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            description: book
                .description
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ext_common::markdown::escape_markdown),
            genre: None,
            original_language: genres
                .iter()
                .find_map(|v| ext_common::metadata::comic_type_language(v))
                .map(str::to_owned),
            genres,
            content_rating: book.adult.then_some(ext_common::api::ContentRating::Adults),
            alt_titles: book
                .alt_info
                .iter()
                .filter_map(|a| a.title.as_deref())
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && !s.eq_ignore_ascii_case(book.info.title.trim())
                        && seen.insert(*s)
                })
                .map(str::to_owned)
                .collect(),
            stats: ext_common::api::MangaStats {
                views: count.and_then(|c| c.views),
                followers: count.and_then(|c| c.followers),
                likes: None,
            },
            extra_info: [
                (
                    "Số chương",
                    count.and_then(|c| c.chapters).map(|v| v.to_string()),
                ),
                (
                    "Nhóm dịch",
                    book.posted_by.as_ref().and_then(Poster::team_name),
                ),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Author {
    #[serde(default)]
    author: Option<AuthorInfo>,
}

#[derive(Deserialize)]
pub(crate) struct AuthorInfo {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    #[serde(rename = "_count")]
    count: Option<Counts>,
    #[serde(rename = "postedBy")]
    posted_by: Option<AuthorInfo>,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "chapterId")]
    id: i32,
    #[serde(rename = "chapterNumber")]
    number: String,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
}

impl Chapter {
    #[must_use]
    pub(crate) fn to_schapter(&self, book_id: &str) -> SChapter {
        let name = self
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| format!("Chapter {}", self.number));
        SChapter {
            url: format!("/books/{book_id}/{}", self.id),
            name,
            number: self
                .number
                .parse()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            scanlators: self
                .posted_by
                .iter()
                .filter_map(|p| p.name.clone())
                .filter(|s| !s.trim().is_empty())
                .collect(),
            stats: ext_common::api::ChapterStats {
                views: self.count.as_ref().and_then(|c| c.views),
                likes: None,
            },
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            date_upload: parse_instant(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChaptersResponse {
    data: ChaptersData,
}

#[derive(Deserialize)]
pub(crate) struct ChaptersData {
    chapters: Vec<Chapter>,
}

impl ChaptersResponse {
    #[must_use]
    pub(crate) fn to_chapters(&self, book_id: &str) -> Vec<SChapter> {
        self.data
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(book_id))
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct TagsResponse {
    pub data: TagsData,
}

#[derive(Deserialize)]
pub(crate) struct TagsData {
    pub tags: Vec<TagOption>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct TagOption {
    pub name: String,
    #[serde(rename = "tagId")]
    pub tag_id: i32,
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapter {
    #[serde(rename = "chapterId")]
    pub chapter_id: i32,
    pub images: Vec<ReaderImage>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderImage {
    pub order: i32,
    pub servers: Vec<ReaderPage>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderPage {
    #[serde(rename = "imageUrl")]
    pub image_url: String,
    #[serde(default, rename = "drmData")]
    pub drm_data: Option<String>,
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ibyte_thumbnails_switch_to_the_compressed_mirror() {
        assert_eq!(
            resolve_thumbnail_url(
                Some("https://p21-ad-sg.ibyteimg.com/obj/tos-alisg-i-375lmtcpo0-sg/abc"),
                "https://minotruyenv5.xyz"
            )
            .as_deref(),
            Some(
                "https://p21-lp-sg.ibyteimg.com/tos-alisg-i-375lmtcpo0-sg/abc~tplv-375lmtcpo0-resize:200:200.webp"
            )
        );
        assert_eq!(
            resolve_thumbnail_url(Some("//cdn.example/a.jpg"), "https://minotruyenv5.xyz")
                .as_deref(),
            Some("https://cdn.example/a.jpg")
        );
        assert_eq!(
            resolve_thumbnail_url(Some("/img/a.jpg"), "https://minotruyenv5.xyz").as_deref(),
            Some("https://minotruyenv5.xyz/img/a.jpg")
        );
        assert_eq!(resolve_thumbnail_url(Some(" "), "https://x"), None);
    }

    #[test]
    fn chapters_fall_back_to_a_numbered_name() {
        let chapter = Chapter {
            count: None,
            posted_by: None,
            title: Some(String::new()),
            id: 3,
            number: "11".to_owned(),
            created_at: Some("2026-12-06T21:23:03.766Z".to_owned()),
        };
        let s_chapter = chapter.to_schapter("54313");
        assert_eq!(s_chapter.url, "/books/54313/3");
        assert_eq!(s_chapter.name, "Chapter 11");
        assert_eq!(s_chapter.chapter_number, 11.0);
        assert_eq!(s_chapter.date_upload, 1_796_592_183_766);
    }
}
