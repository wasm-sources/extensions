use std::collections::HashMap;

use ext_common::api::{Page, SChapter, SManga, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const ALT_TITLES_LABEL: &str = "Tên khác";
const DOUJINSHI_LABEL: &str = "Doujinshi";
const CHARACTER_LABEL: &str = "Nhân vật";
const TRANSLATOR_LABEL: &str = "Dịch giả";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListDto {
    pub manga: Vec<MangaDto>,
    pub current_page: i32,
    pub total_pages: i32,
}

impl ListDto {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.current_page < self.total_pages
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub poster: Option<String>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.poster.clone(),
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: STATUS_UNKNOWN,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailsDto {
    pub manga: MangaDetailsDto,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
    #[serde(default)]
    pub genre_display_map: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetailsDto {
    #[serde(rename = "author")]
    author: Option<String>,
    #[serde(rename = "translationTeam")]
    translation_team: Option<String>,
    #[serde(rename = "status")]
    status: Option<i32>,
    #[serde(rename = "contentCategory")]
    content_category: Option<String>,
    #[serde(rename = "viewNumber")]
    view_number: Option<i64>,
    #[serde(rename = "likeNumber")]
    like_number: Option<i64>,
    #[serde(rename = "followNumber")]
    follow_number: Option<i64>,
    #[serde(rename = "code")]
    code: Option<i64>,
    pub title: String,
    #[serde(default)]
    pub alternate_title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub author_names: Vec<String>,
    #[serde(default)]
    pub translator_names: Vec<String>,
    #[serde(default)]
    pub doujinshi_names: Vec<String>,
    #[serde(default)]
    pub character_names: Vec<String>,
    #[serde(default)]
    pub user_status: Option<i32>,
}

impl DetailsDto {
    #[must_use]
    pub(crate) fn chapter_list(&self, slug: &str) -> Vec<SChapter> {
        self.chapters
            .iter()
            .map(|chapter| {
                let mut item = chapter.to_schapter(slug);
                item.scanlators = self
                    .manga
                    .translator_names
                    .iter()
                    .filter(|s| !s.trim().is_empty())
                    .cloned()
                    .collect();
                item
            })
            .collect()
    }
}

impl MangaDetailsDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, slug: &str, genre_names: &HashMap<String, String>) -> SManga {
        let authors = self.author_names.join(", ");
        let genres: Vec<String> = self
            .genres
            .iter()
            .map(|genre| {
                genre_names
                    .get(genre)
                    .cloned()
                    .unwrap_or_else(|| genre.clone())
            })
            .collect();
        SManga {
            url: slug.to_owned(),
            title: Some(self.title.clone()),
            thumbnail_url: self.poster.clone(),
            author: (!authors.is_empty())
                .then_some(authors)
                .or_else(|| self.author.clone().filter(|s| !s.trim().is_empty())),
            artist: None,
            description: self.markdown(),
            genres: genres.clone(),
            original_language: self
                .content_category
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned)
                .or_else(|| {
                    genres
                        .iter()
                        .find_map(|g| ext_common::metadata::comic_type_language(g))
                        .map(str::to_owned)
                }),
            content_rating: Some(ext_common::api::ContentRating::Adults),
            alt_titles: self
                .alternate_title
                .iter()
                .flat_map(|s| s.split('|'))
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != self.title)
                .map(str::to_owned)
                .collect(),
            stats: ext_common::api::MangaStats {
                views: self.view_number,
                likes: self.like_number,
                followers: self.follow_number,
            },
            extra_info: [
                ("Doujinshi", Some(joined(&self.doujinshi_names))),
                ("Nhân vật", Some(joined(&self.character_names))),
                ("Dịch giả", Some(joined(&self.translator_names))),
                ("Nhóm dịch", self.translation_team.clone()),
                ("Mã truyện", self.code.map(|v| v.to_string())),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value,
                    })
            })
            .collect(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status: match (self.user_status, self.status) {
                (Some(1), _) | (_, Some(2)) => STATUS_COMPLETED,
                (_, Some(3)) => 6,
                (_, Some(1)) => STATUS_ONGOING,
                _ => status_code(self.user_status),
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn markdown(&self) -> Option<String> {
        let mut markdown = MarkdownDescription::default();
        if let Some(description) = &self.description {
            markdown.description_text(description);
        }
        markdown.field(DOUJINSHI_LABEL, Some(&joined(&self.doujinshi_names)));
        markdown.field(CHARACTER_LABEL, Some(&joined(&self.character_names)));
        markdown.field(TRANSLATOR_LABEL, Some(&joined(&self.translator_names)));
        let titles: Vec<String> = self
            .alternate_title
            .as_deref()
            .unwrap_or_default()
            .split('|')
            .filter(|title| title.trim() != self.title)
            .map(str::to_owned)
            .collect();
        markdown.alt_titles(&titles, ALT_TITLES_LABEL);
        markdown.build()
    }
}

fn joined(names: &[String]) -> String {
    names
        .iter()
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.trim())
        .collect::<Vec<_>>()
        .join(", ")
}

fn status_code(user_status: Option<i32>) -> i32 {
    match user_status {
        Some(0) => STATUS_ONGOING,
        Some(1) => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    #[serde(rename = "chapterNumber")]
    chapter_number: Option<f64>,
    #[serde(rename = "viewNumber")]
    view_number: Option<i64>,
    #[serde(rename = "likeNumber")]
    like_number: Option<i64>,
    pub title: String,
    pub slug: String,
    #[serde(default)]
    pub published_at: Option<i64>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        SChapter {
            url: format!("{manga_slug}/{}", self.slug),
            name: self.title.clone(),
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number.unwrap_or(f64::NAN),
            )),
            stats: ext_common::api::ChapterStats {
                views: self.view_number,
                likes: self.like_number,
            },
            chapter_number: -1.0,
            scanlator: None,
            date_upload: self.published_at.unwrap_or(0),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderDto {
    pub chapter: ReaderChapterDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReaderChapterDto {
    #[serde(default)]
    pub content_urls: Vec<String>,
}

impl ReaderDto {
    #[must_use]
    pub(crate) fn to_pages(&self) -> Vec<Page> {
        self.chapter
            .content_urls
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenresDto {
    pub genres: Vec<GenreDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub slug: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_page_follows_the_current_page() {
        let list = ListDto {
            manga: Vec::new(),
            current_page: 1,
            total_pages: 3,
        };
        assert!(list.has_next_page());
    }

    #[test]
    fn alternate_titles_drop_the_main_title() {
        let details = MangaDetailsDto {
            title: "A".to_owned(),
            alternate_title: Some("A|B".to_owned()),
            description: None,
            poster: None,
            genres: Vec::new(),
            author_names: Vec::new(),
            translator_names: Vec::new(),
            doujinshi_names: Vec::new(),
            character_names: Vec::new(),
            author: None,
            translation_team: None,
            status: None,
            content_category: None,
            view_number: None,
            like_number: None,
            follow_number: None,
            code: None,
            user_status: None,
        };
        let markdown = details.markdown().expect("markdown");
        assert!(markdown.contains("Tên khác"));
        assert!(markdown.contains('B'));
        assert!(!markdown.contains("- A"));
    }
}
