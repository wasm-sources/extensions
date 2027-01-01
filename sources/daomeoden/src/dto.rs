use ext_common::api::SChapter;
use scraper::Html;
use serde::Deserialize;

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const CANCELLED: i32 = 5;

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(default)]
    data: Vec<Book>,
    #[serde(default)]
    pagination: Pagination,
}

impl SearchResponse {
    #[must_use]
    pub(crate) fn into_page(self) -> (Vec<ext_common::api::SManga>, bool) {
        let mangas = self.data.iter().map(Book::to_smanga).collect();
        (mangas, self.pagination.has_next)
    }
}

#[derive(Default, Deserialize)]
struct Pagination {
    #[serde(default)]
    has_next: bool,
}

#[derive(Default, Deserialize)]
pub(crate) struct Images {
    #[serde(default)]
    cover_url: Option<String>,
}

#[derive(Default, Deserialize)]
pub(crate) struct Named {
    #[serde(default)]
    name: String,
}

#[derive(Default, Deserialize)]
pub(crate) struct Book {
    #[serde(default)]
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    images: Images,
}

impl Book {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> ext_common::api::SManga {
        ext_common::api::SManga {
            url: self.url.clone(),
            title: Some(pick(&self.name, &self.title)),
            thumbnail_url: self.images.cover_url.clone(),
            status: parse_status(self.status.as_deref()),
            ..ext_common::api::SManga::default()
        }
    }
}

fn pick(name: &str, title: &str) -> String {
    if name.is_empty() {
        title.to_owned()
    } else {
        name.to_owned()
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct DetailResponse {
    #[serde(default)]
    data: Detail,
}

impl DetailResponse {
    #[must_use]
    pub(crate) fn into_detail(self) -> Detail {
        self.data
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct Detail {
    #[serde(default)]
    authors: Vec<Named>,
    #[serde(default)]
    is_adult: bool,
    statics: Option<Statics>,
    views: Option<i64>,
    bookmarks: Option<i64>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<Named>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    images: Images,
    #[serde(default)]
    categories: Vec<Named>,
    #[serde(default)]
    tags: Vec<Named>,
}

#[derive(Deserialize)]
struct Statics {
    views_all: Option<i64>,
}
impl Detail {
    #[must_use]
    pub(crate) fn into_smanga(self, manga_url: &str) -> ext_common::api::SManga {
        let mut genres: Vec<String> = Vec::new();
        for named in self.categories.iter().chain(self.tags.iter()) {
            if !genres.contains(&named.name) {
                genres.push(named.name.clone());
            }
        }
        let genre = genres.join(", ");
        ext_common::api::SManga {
            url: manga_url.to_owned(),
            title: Some(pick(&self.name, &self.title)),
            thumbnail_url: self.images.cover_url.clone(),
            status: parse_status(self.status.as_ref().map(|status| status.name.as_str())),
            original_language: genres
                .iter()
                .find_map(|v| ext_common::metadata::comic_type_language(v))
                .map(str::to_owned),
            genres,
            content_rating: self
                .is_adult
                .then_some(ext_common::api::ContentRating::Adults),
            stats: ext_common::api::MangaStats {
                views: self.statics.and_then(|s| s.views_all).or(self.views),
                followers: self.bookmarks,
                likes: None,
            },
            author: Some(
                self.authors
                    .iter()
                    .map(|v| v.name.trim())
                    .filter(|n| !n.is_empty())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
            .filter(|s| !s.is_empty())
            .or(self.author)
            .filter(|author| !author.trim().is_empty() && author != "Đang cập nhật"),
            genre: (!genre.is_empty()).then_some(genre),
            description: self.description.as_deref().map(html_text),
            ..ext_common::api::SManga::default()
        }
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct ChapterList {
    #[serde(default)]
    data: Vec<Chapter>,
}

impl ChapterList {
    #[must_use]
    pub(crate) fn into_chapters(self) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = self.data.iter().map(Chapter::to_schapter).collect();
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        chapters
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct Chapter {
    #[serde(default)]
    number: f64,
    views: Option<i64>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    url: String,
}

impl Chapter {
    fn to_schapter(&self) -> SChapter {
        SChapter {
            url: self.url.clone(),
            name: if self.title.is_empty() {
                format!("Chapter {}", self.number)
            } else {
                self.title.clone()
            },
            number: Some(self.number.to_string()),
            stats: ext_common::api::ChapterStats {
                views: self.views,
                likes: None,
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter_number field requires f32 alongside the full precision number"
            )]
            chapter_number: self.number as f32,
            date_upload: parse_chapter_date(self.updated_at.as_deref()),
            ..SChapter::default()
        }
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct ChapterDetailResponse {
    #[serde(default)]
    data: ChapterDetail,
}

impl ChapterDetailResponse {
    #[must_use]
    pub(crate) fn into_images(self) -> Vec<String> {
        self.data.images
    }
}

#[derive(Default, Deserialize)]
struct ChapterDetail {
    #[serde(default)]
    images: Vec<String>,
}

fn parse_chapter_date(raw: Option<&str>) -> i64 {
    crate::date::parse_chapter_date(raw)
}

#[must_use]
pub(crate) fn html_text(fragment: &str) -> String {
    let doc = Html::parse_fragment(fragment);
    let mut words: Vec<&str> = Vec::new();
    for text in doc.root_element().text() {
        words.extend(text.split_whitespace());
    }
    words.join(" ")
}

#[must_use]
pub(crate) fn parse_status(status: Option<&str>) -> i32 {
    match status.map(|status| status.trim().to_lowercase()) {
        Some(status) => match status.as_str() {
            "ongoing" | "đang ra" => ONGOING,
            "completed" | "hoàn thành" | "full" => COMPLETED,
            "hiatus" | "tạm ngưng" => ON_HIATUS,
            "cancelled" => CANCELLED,
            "dropped" | "drop" => 7,
            _ => 0,
        },
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_prefer_the_name_and_fall_back_to_the_title() {
        let named: Book = serde_json::from_str(r#"{"name":"A","title":"B"}"#).unwrap();
        assert_eq!(named.to_smanga().title.as_deref(), Some("A"));
        let named: Book = serde_json::from_str(r#"{"name":"","title":"B"}"#).unwrap();
        assert_eq!(named.to_smanga().title.as_deref(), Some("B"));
    }

    #[test]
    fn statuses_accept_both_languages() {
        assert_eq!(parse_status(Some("Ongoing")), ONGOING);
        assert_eq!(parse_status(Some("Đang ra")), ONGOING);
        assert_eq!(parse_status(Some(" full ")), COMPLETED);
        assert_eq!(parse_status(Some("Tạm ngưng")), ON_HIATUS);
        assert_eq!(parse_status(Some("Dropped")), 7);
        assert_eq!(parse_status(Some("???")), 0);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn html_fragments_lose_their_tags_and_extra_spaces() {
        assert_eq!(
            html_text("Đọc truyện \"A\" tại b.com"),
            "Đọc truyện \"A\" tại b.com"
        );
        assert_eq!(html_text("<p>a</p>\n<p> b </p>"), "a b");
        assert_eq!(html_text("<b>x</b>y"), "x y");
    }

    #[test]
    fn details_merge_categories_and_tags_without_duplicates() {
        let detail: Detail = serde_json::from_str(
            r#"{"name":"A","status":{"name":"completed"},"author":"Đang cập nhật",
                "categories":[{"name":"Manga"},{"name":"Hentai"}],
                "tags":[{"name":"Manga"},{"name":"Adult"}]}"#,
        )
        .unwrap();
        let manga = detail.into_smanga("/truyen-tranh/a-1");
        assert_eq!(manga.genre.as_deref(), Some("Manga, Hentai, Adult"));
        assert_eq!(manga.status, COMPLETED);
        assert_eq!(manga.author, None);
        assert_eq!(manga.url, "/truyen-tranh/a-1");
    }

    #[test]
    fn chapters_are_sorted_newest_first() {
        let list: ChapterList = serde_json::from_str(
            r#"{"data":[{"number":31.2,"title":"c"},{"number":32,"title":""},{"number":31.1,"title":"b"}]}"#,
        )
        .unwrap();
        let chapters = list.into_chapters();
        assert_eq!(chapters.first().unwrap().name, "Chapter 32");
        assert!((chapters.get(1).unwrap().chapter_number - 31.2).abs() < f32::EPSILON);
        assert_eq!(chapters.get(2).unwrap().name, "b");
    }

    #[test]
    fn search_pages_report_has_next() {
        let page: SearchResponse =
            serde_json::from_str(r#"{"data":[{"name":"A"}],"pagination":{"has_next":true}}"#)
                .unwrap();
        let (mangas, has_next) = page.into_page();
        assert_eq!(mangas.len(), 1);
        assert!(has_next);
        let empty: SearchResponse = serde_json::from_str("{}").unwrap();
        assert!(!empty.into_page().1);
    }
}
