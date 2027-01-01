use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use serde::{Deserialize, Serialize};

use crate::date::parse_pool_date;
use crate::markdown::{Description, dtext_to_markdown};

const TAG_ARTIST: i32 = 1;
const TAG_STUDIO: i32 = 2;
const TAG_COPYRIGHT: i32 = 3;
const TAG_CHARACTER: i32 = 4;
const TAG_GENRE: i32 = 5;
const TAG_MEDIUM: i32 = 8;
const TAG_LANGUAGE: i32 = 21;

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

pub(crate) const CONTENT_RATINGS: &[(&str, &str)] = &[("s", "G"), ("q", "R15+"), ("e", "R18+")];

#[derive(Deserialize)]
pub(crate) struct BookList {
    pub pools: Page<Pool>,
    pub series: Page<Series>,
}

#[derive(Deserialize)]
pub(crate) struct Page<T> {
    pub data: Vec<T>,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    id: String,
    name: String,
    #[serde(rename = "sample_url", default)]
    sample_url: Option<String>,
    #[serde(rename = "firstPool", default)]
    first_pool: Option<Pool>,
}

#[derive(Deserialize)]
pub(crate) struct GraphQlResponse<T> {
    pub data: Option<T>,
    pub errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
pub(crate) struct GraphQlError {
    pub message: String,
}

#[derive(Serialize)]
pub(crate) struct GraphQlRequest<'a, V> {
    #[serde(rename = "operationName")]
    pub operation_name: &'a str,
    pub query: &'a str,
    pub variables: V,
}

#[derive(Deserialize)]
pub(crate) struct SeriesData {
    #[serde(rename = "seriesV2")]
    pub series: Option<SeriesDetails>,
}

#[derive(Serialize)]
pub(crate) struct SeriesVariables<'a> {
    #[serde(rename = "seriesId")]
    pub series_id: &'a str,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetails {
    name: String,
    #[serde(rename = "nameJa", default)]
    name_ja: Option<String>,
    #[serde(rename = "descriptionEn", default)]
    description_en: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "isCompleted")]
    is_completed: bool,
    #[serde(rename = "poolCount")]
    pub pool_count: i32,
    #[serde(rename = "coverPool", default)]
    cover_pool: Option<CoverPool>,
    #[serde(default)]
    tags: Vec<SeriesTag>,
    pools: Vec<SeriesPool>,
}

#[derive(Deserialize)]
pub(crate) struct CoverPool {
    #[serde(rename = "coverPost", default)]
    cover_post: Option<CoverPost>,
}

#[derive(Deserialize)]
pub(crate) struct CoverPost {
    #[serde(rename = "previewUrl", default)]
    preview_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesPool {
    id: String,
    #[serde(rename = "nameEn", default)]
    name_en: Option<String>,
    #[serde(default)]
    name: Option<String>,
    status: String,
    #[serde(rename = "isBlacklisted")]
    is_blacklisted: bool,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "sequenceV2")]
    sequence: i32,
    #[serde(default)]
    tags: Vec<SeriesTag>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesTag {
    #[serde(rename = "tagType")]
    kind: i32,
    #[serde(rename = "nameEn", default)]
    name_en: Option<String>,
    name: String,
}

impl SeriesTag {
    fn display_name(&self) -> String {
        self.name_en
            .clone()
            .unwrap_or_else(|| self.name.replace('_', " "))
    }
}

#[derive(Deserialize)]
pub(crate) struct Pool {
    id: String,
    name: Option<String>,
    #[serde(rename = "name_ja", default)]
    name_ja: Option<String>,
    #[serde(rename = "description_en", default)]
    description_en: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "created_at")]
    created_at: String,
    #[serde(rename = "post_count")]
    pub post_count: i32,
    #[serde(rename = "fav_count", default)]
    fav_count: Option<i32>,
    #[serde(default)]
    rating: Option<String>,
    #[serde(rename = "sample_url", default)]
    sample_url: Option<String>,
    #[serde(default)]
    tags: Vec<Tag>,
    #[serde(rename = "post_tags", default)]
    post_tags: Vec<Tag>,
    #[serde(rename = "redirect_to_signup", default)]
    pub redirect_to_signup: bool,
    #[serde(default)]
    pub posts: Vec<Post>,
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    #[serde(rename = "type")]
    kind: i32,
    #[serde(rename = "name_en", default)]
    name_en: Option<String>,
    #[serde(rename = "tagName")]
    name: String,
}

impl Tag {
    fn display_name(&self) -> String {
        self.name_en
            .clone()
            .unwrap_or_else(|| self.name.replace('_', " "))
    }
}

#[derive(Deserialize)]
pub(crate) struct Post {
    #[serde(default)]
    pub sequence: Option<i32>,
    #[serde(rename = "file_url", default)]
    pub file_url: Option<String>,
    #[serde(rename = "redirect_to_signup", default)]
    pub redirect_to_signup: bool,
}

fn names_of(tags: &[(i32, String)], kind: i32) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for (tag_kind, name) in tags {
        if *tag_kind == kind && !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    (!names.is_empty()).then(|| names.join(", "))
}

fn genres(tags: &[(i32, String)]) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for kind in [TAG_MEDIUM, TAG_GENRE, TAG_COPYRIGHT] {
        for (tag_kind, name) in tags {
            if *tag_kind == kind && !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
    }
    (!names.is_empty()).then(|| names.join(", "))
}

fn markdown_text(text: Option<&str>) -> Option<String> {
    text.map(dtext_to_markdown)
}

impl Series {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/series/{}", self.id),
            title: Some(self.name.clone()),
            thumbnail_url: self.sample_url.clone().or_else(|| {
                self.first_pool
                    .as_ref()
                    .and_then(|pool| pool.sample_url.clone())
            }),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl SeriesDetails {
    pub(crate) fn books(&self) -> Vec<&SeriesPool> {
        self.pools
            .iter()
            .filter(|pool| pool.status != "deleted" && !pool.is_blacklisted)
            .collect()
    }

    pub(crate) fn to_details(&self, manga: &SManga, logged_in: bool) -> SManga {
        let visible = self.books();
        let mut tags: Vec<(i32, String)> = self
            .tags
            .iter()
            .map(|tag| (tag.kind, tag.display_name()))
            .collect();
        tags.extend(
            visible
                .iter()
                .flat_map(|pool| pool.tags.iter().map(|tag| (tag.kind, tag.display_name()))),
        );
        let text = self
            .description_en
            .as_deref()
            .or(self.description.as_deref());
        let count = if visible.len() < usize::try_from(self.pool_count).unwrap_or(usize::MAX)
            && !logged_in
        {
            format!(
                "{} of {} books, log in via WebView for all",
                visible.len(),
                self.pool_count
            )
        } else {
            format!("{} books", visible.len())
        };
        let language = names_of(&tags, TAG_LANGUAGE);
        let mut description = Description::new();
        description.info([Some(count.as_str()), language.as_deref()]);
        description.markdown(markdown_text(text).as_deref());
        description.alt_titles(
            &self
                .name_ja
                .iter()
                .filter(|name_ja| **name_ja != self.name)
                .cloned()
                .collect::<Vec<_>>(),
        );
        SManga {
            title: Some(self.name.clone()),
            thumbnail_url: manga.thumbnail_url.clone().or_else(|| self.cover_preview()),
            author: names_of(&tags, TAG_ARTIST),
            artist: names_of(&tags, TAG_ARTIST),
            genre: genres(&tags),
            status: if self.is_completed {
                STATUS_COMPLETED
            } else {
                STATUS_ONGOING
            },
            alt_titles: self
                .name_ja
                .iter()
                .filter(|v| **v != self.name)
                .cloned()
                .collect(),
            description: description.build(),
            ..manga.clone()
        }
    }

    fn cover_preview(&self) -> Option<String> {
        self.cover_pool
            .as_ref()
            .and_then(|cover| cover.cover_post.as_ref())
            .and_then(|post| post.preview_url.clone())
    }

    pub(crate) fn to_s_chapter_list(&self) -> Vec<SChapter> {
        let mut books = self.books();
        books.sort_by_key(|pool| std::cmp::Reverse(pool.sequence));
        books.iter().map(|pool| pool.to_s_chapter()).collect()
    }
}

impl SeriesPool {
    fn to_s_chapter(&self) -> SChapter {
        let name = self
            .name_en
            .clone()
            .or_else(|| self.name.clone())
            .map_or_else(
                || format!("Book {}", self.sequence),
                |name| name.replace('_', " "),
            );
        SChapter {
            url: format!("/books/{}", self.id),
            name,
            number: Some(self.sequence.to_string()),
            chapter_number: sequence_number(self.sequence),
            date_upload: self.created_at.parse::<i64>().unwrap_or_default() * 1000,
            ..SChapter::default()
        }
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn sequence_number(sequence: i32) -> f32 {
    sequence as f32
}

impl Pool {
    pub(crate) fn to_smanga(&self) -> Option<SManga> {
        self.name.as_ref().map(|name| SManga {
            url: format!("/books/{}", self.id),
            title: Some(name.clone()),
            thumbnail_url: self.sample_url.clone(),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        })
    }

    pub(crate) fn to_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let title = self
            .name
            .clone()
            .ok_or_else(|| SourceError::Other("Pool has no name".to_owned()))?;
        let mut tags: Vec<(i32, String)> = self
            .tags
            .iter()
            .map(|tag| (tag.kind, tag.display_name()))
            .collect();
        tags.extend(
            self.post_tags
                .iter()
                .map(|tag| (tag.kind, tag.display_name())),
        );
        let text = self
            .description_en
            .as_deref()
            .or(self.description.as_deref());
        let pages = if self.posts.len() < usize::try_from(self.post_count).unwrap_or(usize::MAX) {
            format!("{} of {} pages", self.posts.len(), self.post_count)
        } else {
            format!("{} pages", self.post_count)
        };
        let rating = self
            .rating
            .as_deref()
            .and_then(|rating| CONTENT_RATINGS.iter().find(|(key, _)| *key == rating))
            .map(|(_, label)| *label);
        let favorites = self
            .fav_count
            .filter(|count| *count > 0)
            .map(|count| format!("♥ {count}"));
        let language = names_of(&tags, TAG_LANGUAGE);
        let mut description = Description::new();
        description.info([
            Some(pages.as_str()),
            rating,
            language.as_deref(),
            favorites.as_deref(),
        ]);
        description.markdown(markdown_text(text).as_deref());
        description.field("Circle", names_of(&tags, TAG_STUDIO).as_deref());
        description.field("Characters", names_of(&tags, TAG_CHARACTER).as_deref());
        description.alt_titles(
            &self
                .name_ja
                .iter()
                .filter(|name_ja| **name_ja != title)
                .cloned()
                .collect::<Vec<_>>(),
        );
        let alt_titles = self
            .name_ja
            .iter()
            .filter(|v| **v != title)
            .cloned()
            .collect();
        Ok(SManga {
            title: Some(title),
            thumbnail_url: self
                .sample_url
                .clone()
                .or_else(|| manga.thumbnail_url.clone()),
            author: names_of(&tags, TAG_ARTIST),
            artist: names_of(&tags, TAG_ARTIST),
            genre: genres(&tags),
            alt_titles,
            content_rating: match self.rating.as_deref() {
                Some("s") => Some(ext_common::api::ContentRating::Everyone),
                Some("q") => Some(ext_common::api::ContentRating::Mature),
                Some("e") => Some(ext_common::api::ContentRating::Adults),
                _ => None,
            },
            stats: ext_common::api::MangaStats {
                likes: self.fav_count.filter(|n| *n > 0).map(i64::from),
                ..Default::default()
            },
            extra_info: [
                ("Circle", names_of(&tags, TAG_STUDIO)),
                ("Characters", names_of(&tags, TAG_CHARACTER)),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value: value.filter(|v| !v.trim().is_empty())?,
                })
            })
            .collect(),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            description: description.build(),
            ..manga.clone()
        })
    }

    pub(crate) fn to_s_chapter(&self) -> SChapter {
        SChapter {
            url: format!("/books/{}", self.id),
            name: "Book".to_owned(),
            date_upload: parse_pool_date(&self.created_at),
            ..SChapter::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Pool, names_of};

    #[test]
    fn names_keep_first_order_and_skip_repeats() {
        let tags = vec![
            (1, "JMoz".to_owned()),
            (1, "Other".to_owned()),
            (1, "JMoz".to_owned()),
            (5, "Comedy".to_owned()),
        ];
        assert_eq!(names_of(&tags, 1), Some("JMoz, Other".to_owned()));
        assert_eq!(names_of(&tags, 4), None);
    }

    #[test]
    fn pool_chapter_name_and_date() {
        let pool = Pool {
            id: "abc".to_owned(),
            name: Some("Pool".to_owned()),
            name_ja: None,
            description_en: None,
            description: None,
            created_at: "2026-10-10 12:17".to_owned(),
            post_count: 3,
            fav_count: None,
            rating: None,
            sample_url: None,
            tags: Vec::new(),
            post_tags: Vec::new(),
            redirect_to_signup: false,
            posts: Vec::new(),
        };
        let chapter = pool.to_s_chapter();
        assert_eq!(chapter.url, "/books/abc");
        assert_eq!(chapter.name, "Book");
        assert_eq!(chapter.date_upload, 1_791_670_620_000);
    }
}
