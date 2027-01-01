use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct CatalogResponseDto {
    pub titles: Vec<SearchResponseTitlesDto>,
    pub page: i32,
    #[serde(rename = "totalPages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponseTitlesDto {
    #[serde(rename = "_id")]
    id: String,
    title: String,
    cover: String,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

impl SearchResponseTitlesDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, ignored_genres: &[String]) -> Option<SManga> {
        if !ignored_genres.is_empty()
            && self
                .genres
                .iter()
                .any(|genre| ignored_genres.contains(genre))
        {
            return None;
        }
        if self.kind.as_deref() == Some("novel") {
            return None;
        }
        Some(SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.clone()),
            ..SManga::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct SMangaDto {
    #[serde(flatten)]
    metadata: Metadata,
    #[serde(rename = "_id")]
    id: String,
    title: String,
    cover: String,
    #[serde(default, rename = "alternativeTitles")]
    alternative_titles: Option<Vec<String>>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default, rename = "translation_status")]
    translation_status: Option<String>,
    #[serde(default)]
    genres: Option<Vec<String>>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default, rename = "authorRef")]
    author_ref: Option<Vec<SMangaStaffDto>>,
    #[serde(default, rename = "illustratorRef")]
    illustrator_ref: Option<Vec<SMangaStaffDto>>,
    #[serde(default, rename = "ageRating")]
    age_rating: Option<String>,
}

impl SMangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = self
            .description
            .clone()
            .unwrap_or_else(|| "null".to_owned());
        description.push_str("\n\nАльтернативні назви: ");
        description.push_str(
            &self
                .alternative_titles
                .as_ref()
                .map_or_else(|| "null".to_owned(), |titles| titles.join(",")),
        );
        let author = self.author_ref.as_deref().map(staff_names);
        let artist = self.illustrator_ref.as_deref().map(staff_names);
        let mut genres = Vec::new();
        if let Some(age_rating) = &self.age_rating {
            genres.push(age_rating.clone());
        }
        genres.push(manga_type(self.kind.as_deref()).to_owned());
        if let Some(values) = &self.genres {
            genres.extend(values.iter().cloned());
        }
        if let Some(values) = &self.tags {
            genres.extend(values.iter().cloned());
        }
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.clone()),
            description: Some(description),
            author: author.filter(|name| !name.trim().is_empty()),
            artist: artist.filter(|name| !name.trim().is_empty()),
            genre: Some(genres.join(", ")),
            genres,
            alt_titles: self
                .metadata
                .english_title
                .iter()
                .chain(self.metadata.original_title.iter())
                .chain(self.alternative_titles.iter().flatten())
                .cloned()
                .collect(),
            banner: self
                .metadata
                .background_cover
                .clone()
                .filter(|v| !v.is_empty()),
            original_language: self
                .kind
                .as_deref()
                .and_then(|kind| match kind.to_lowercase().as_str() {
                    "western" => Some("en"),
                    "мальописи" => Some("uk"),
                    _ => ext_common::metadata::comic_type_language(kind),
                })
                .map(str::to_owned),
            rating: self
                .metadata
                .rating
                .and_then(|v| ext_common::metadata::rating_from_scale(v, 5.0, None)),
            stats: ext_common::api::MangaStats {
                views: self.metadata.views,
                likes: self
                    .metadata
                    .likes
                    .as_ref()
                    .and_then(|v| i64::try_from(v.len()).ok()),
                followers: self.metadata.bookmark_count,
            },
            extra_info: [
                ("Статус тайтлу", self.metadata.title_status.clone()),
                (
                    "Прогрес перекладу",
                    Some(format!(
                        "{}/{}",
                        self.metadata.chapters.unwrap_or(0),
                        self.metadata.total_chapters.unwrap_or(0)
                    )),
                ),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            status: match self.translation_status.as_deref() {
                Some("Покинуто") => 7,
                Some("Завершено") => 2,
                Some("Перекладається") => 1,
                _ => 0,
            },
            ..SManga::default()
        }
    }
}

fn staff_names(staff: &[SMangaStaffDto]) -> String {
    staff
        .iter()
        .map(|member| member.name.clone().unwrap_or_else(|| "null".to_owned()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn manga_type(kind: Option<&str>) -> &'static str {
    match kind {
        Some("manga") => "Манґа",
        Some("manhwa") => "Манхва",
        Some("manhua") => "Маньхва",
        Some("western") => "Вестерн",
        Some("Мальописи") => "Мальопис",
        Some("novel") => "Новела",
        _ => "ЧЗХ",
    }
}

#[derive(Deserialize)]
pub(crate) struct SMangaStaffDto {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponseDto {
    #[serde(rename = "_id")]
    id: String,
    views: Option<i64>,
    #[serde(rename = "likeCount")]
    like_count: Option<i64>,
    title: String,
    #[serde(rename = "chapterNumber")]
    chapter_number: f64,
    #[serde(rename = "volumeNumber")]
    volume_number: i32,
    #[serde(default, rename = "chapterName")]
    chapter_name: Option<String>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
    #[serde(default, rename = "updatedAt")]
    updated_at: Option<String>,
    #[serde(default)]
    teams: Option<Vec<SMangaStaffDto>>,
}

impl ChapterResponseDto {
    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let number = format_number(self.chapter_number);
        SChapter {
            url: format!("{}/{number}/{}", self.id, self.title),
            name: format!(
                "Том {} Розділ {number} {}",
                self.volume_number,
                self.chapter_name.as_deref().unwrap_or("")
            ),
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number,
            )),
            volume: Some(self.volume_number.to_string()),
            scanlators: self
                .teams
                .iter()
                .flatten()
                .filter_map(|m| m.name.clone())
                .collect(),
            stats: ext_common::api::ChapterStats {
                views: self.views,
                likes: self.like_count,
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter number is f32"
            )]
            chapter_number: self.chapter_number as f32,
            date_upload: parse_instant(
                self.created_at
                    .as_deref()
                    .or(self.updated_at.as_deref())
                    .unwrap_or(""),
            ),
            scanlator: self.teams.as_ref().map(|teams| staff_names(teams)),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesList {
    pub pages: Vec<String>,
}

fn format_number(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    english_title: Option<String>,
    original_title: Option<String>,
    #[serde(rename = "background_cover")]
    background_cover: Option<String>,
    rating: Option<f64>,
    views: Option<i64>,
    likes: Option<Vec<String>>,
    bookmark_count: Option<i64>,
    #[serde(rename = "title_status")]
    title_status: Option<String>,
    chapters: Option<i64>,
    total_chapters: Option<i64>,
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_and_urls_match_the_original_format() {
        let chapter = ChapterResponseDto {
            views: None,
            like_count: None,
            id: "abc".to_owned(),
            title: "work".to_owned(),
            chapter_number: 66.0,
            volume_number: 2,
            chapter_name: Some("Хто кому чоловік?".to_owned()),
            created_at: Some("2026-12-04T14:47:35.388Z".to_owned()),
            updated_at: None,
            teams: Some(vec![SMangaStaffDto {
                name: Some("Морська Солянка".to_owned()),
            }]),
        };
        let s_chapter = chapter.to_schapter();
        assert_eq!(s_chapter.name, "Том 2 Розділ 66 Хто кому чоловік?");
        assert_eq!(s_chapter.url, "abc/66/work");
        assert_eq!(s_chapter.chapter_number, 66.0);
        assert_eq!(s_chapter.scanlator.as_deref(), Some("Морська Солянка"));
        assert_eq!(s_chapter.date_upload, 1_796_395_655_388);
    }

    #[test]
    fn catalog_entries_skip_novels_and_ignored_genres() {
        let entry = SearchResponseTitlesDto {
            id: "1".to_owned(),
            title: "t".to_owned(),
            cover: "c".to_owned(),
            genres: vec!["Драма".to_owned()],
            kind: Some("novel".to_owned()),
        };
        assert!(entry.to_smanga(&[]).is_none());
        let entry = SearchResponseTitlesDto {
            kind: Some("manga".to_owned()),
            ..entry
        };
        assert!(entry.to_smanga(&["Драма".to_owned()]).is_none());
        assert!(entry.to_smanga(&[]).is_some());
    }

    #[test]
    fn genre_lists_start_with_the_age_rating_and_type() {
        let manga = SMangaDto {
            metadata: Metadata::default(),
            id: "1".to_owned(),
            title: "t".to_owned(),
            cover: "c".to_owned(),
            alternative_titles: Some(vec!["A".to_owned(), "B".to_owned()]),
            description: Some("d".to_owned()),
            kind: Some("manhua".to_owned()),
            translation_status: Some("Перекладається".to_owned()),
            genres: Some(vec!["Драма".to_owned()]),
            tags: Some(vec!["Магія".to_owned()]),
            author_ref: Some(vec![SMangaStaffDto {
                name: Some("A".to_owned()),
            }]),
            illustrator_ref: None,
            age_rating: Some("16+".to_owned()),
        };
        let smanga = manga.to_smanga();
        assert_eq!(smanga.genre.as_deref(), Some("16+, Маньхва, Драма, Магія"));
        assert_eq!(smanga.status, 1);
        assert_eq!(
            smanga.description.as_deref(),
            Some("d\n\nАльтернативні назви: A,B")
        );
    }
}
