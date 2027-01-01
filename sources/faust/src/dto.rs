use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Deserialize)]
pub(crate) struct SearchResponseDto {
    #[serde(default)]
    pub page: i32,
    #[serde(rename = "totalPages", default)]
    pub total_pages: i32,
    pub titles: Vec<TitleDto>,
}

#[derive(Deserialize)]
pub(crate) struct TitleDto {
    name: String,
    slug: String,
    #[serde(rename = "coverImageUrl")]
    cover_image_url: String,
}

impl TitleDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.cover_image_url.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            memo: Map::new(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SMangaDto {
    name: String,
    #[serde(rename = "coverImageUrl")]
    cover_image_url: String,
    #[serde(default)]
    description: Option<String>,
    slug: String,
    #[serde(default)]
    artists: Option<Vec<Person>>,
    #[serde(default)]
    authors: Option<Vec<Person>>,
    #[serde(rename = "mangaType", default)]
    manga_type: Option<String>,
    #[serde(rename = "ageBracket", default)]
    age_bracket: Option<String>,
    #[serde(default)]
    tags: Option<Vec<Tags>>,
    #[serde(default)]
    genres: Option<Vec<Tags>>,
    #[serde(rename = "translationStatus", default)]
    translation_status: Option<String>,
    #[serde(rename = "averageRating", default)]
    average_rating: Option<f32>,
    #[serde(rename = "bookmarksCount", default)]
    bookmarks_count: Option<i32>,
    #[serde(rename = "englishName", default)]
    english_name: Option<String>,
    #[serde(rename = "originalName")]
    original_name: Option<String>,
    #[serde(rename = "additionalTitles", default)]
    additional_titles: Vec<String>,
    #[serde(rename = "viewsCount")]
    views_count: Option<i64>,
    #[serde(rename = "publicationStatus")]
    publication_status: Option<String>,
    #[serde(rename = "releasedChaptersCount")]
    released: Option<i32>,
    #[serde(rename = "translatedChaptersCount")]
    translated: Option<i32>,
    #[serde(rename = "votesCount", default)]
    votes_count: Option<i32>,
    #[serde(default)]
    volumes: Option<Vec<VolumesListDto>>,
}

impl SMangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = String::new();
        description.push_str(self.description.as_deref().unwrap_or("null"));
        description.push_str("\n\nАльтернативні назви: ");
        description.push_str(self.english_name.as_deref().unwrap_or("null"));
        description.push_str("\nРейтинг: ");
        description.push_str(&fixed(self.average_rating.unwrap_or(0.0), 2));
        description.push_str("/5 (");
        description.push_str(&number(self.votes_count.unwrap_or(0)));
        description.push_str("), В закладках: ");
        description.push_str(&number(self.bookmarks_count.unwrap_or(0)));
        let mut genre: Vec<String> = Vec::new();
        if let Some(bracket) = self.age_bracket.as_deref().and_then(age_bracket) {
            genre.push(bracket.to_owned());
        }
        genre.push(manga_type(self.manga_type.as_deref()).to_owned());
        for name in self
            .genres
            .iter()
            .flatten()
            .chain(self.tags.iter().flatten())
        {
            genre.push(name.name.clone());
        }
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.cover_image_url.clone()),
            artist: join_people(self.artists.as_deref()),
            author: join_people(self.authors.as_deref()),
            alt_titles: self
                .english_name
                .iter()
                .chain(&self.original_name)
                .chain(&self.additional_titles)
                .cloned()
                .collect(),
            original_language: match self.manga_type.as_deref().map(str::to_lowercase).as_deref() {
                Some("doujinshi" | "manga") => Some("ja"),
                Some("manhwa") => Some("ko"),
                Some("manhua") => Some("zh"),
                Some("comics") => Some("en"),
                Some("malyopys") => Some("uk"),
                _ => None,
            }
            .map(str::to_owned),
            rating: self
                .average_rating
                .filter(|_| self.votes_count.unwrap_or(0) > 0)
                .and_then(|v| {
                    ext_common::metadata::rating_from_scale(f64::from(v), 5.0, self.votes_count)
                }),
            stats: ext_common::api::MangaStats {
                followers: self.bookmarks_count.map(i64::from),
                views: self.views_count,
                likes: None,
            },
            content_rating: match self.age_bracket.as_deref() {
                Some("FitForAll") => Some(ext_common::api::ContentRating::Everyone),
                Some("ThirteenPlus") => Some(ext_common::api::ContentRating::Teen),
                Some("SixteenPlus") => Some(ext_common::api::ContentRating::Mature),
                Some("AdultsOnly") => Some(ext_common::api::ContentRating::Adults),
                _ => None,
            },
            extra_info: vec![
                ext_common::api::ExtraInfo {
                    label: "Статус тайтлу".to_owned(),
                    value: match self.publication_status.as_deref() {
                        Some("Ongoing") => "Триває",
                        Some("Paused") => "Призупинено",
                        Some("Completed") => "Закінчено",
                        Some("Hiatus") => "Гіатус",
                        _ => "Невідомо",
                    }
                    .to_owned(),
                },
                ext_common::api::ExtraInfo {
                    label: "Прогрес перекладу".to_owned(),
                    value: format!(
                        "{}/{}",
                        self.translated.unwrap_or(0),
                        self.released.unwrap_or(0)
                    ),
                },
            ],
            description: Some(description),
            genre: Some(genre.join(", ")),
            genres: genre,
            status: match self.translation_status.as_deref() {
                Some("Inactive") => 7,
                Some("Translated") => 2,
                Some("Active") => 1,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            memo: Map::new(),
            initialized: true,
            ..Default::default()
        }
    }

    #[must_use]
    pub(crate) fn make_schapters(&self, manga_slug: &str) -> Vec<SChapter> {
        self.volumes
            .iter()
            .flatten()
            .flat_map(|volume| volume.chapters.iter())
            .map(|chapter| chapter.to_schapter(manga_slug, self.age_bracket.as_deref()))
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct Person {
    #[serde(rename = "firstName", default)]
    first_name: Option<String>,
    #[serde(rename = "lastName", default)]
    last_name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Tags {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct VolumesListDto {
    pub chapters: Vec<ChaptersListDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChaptersListDto {
    name: String,
    slug: String,
    #[serde(rename = "volumeOrder")]
    volume_order: f32,
    #[serde(rename = "likesCount")]
    likes: Option<i64>,
    #[serde(rename = "viewsCount")]
    views: Option<i64>,
    number: f32,
    #[serde(rename = "updatedDate", default)]
    updated_date: Option<String>,
    #[serde(rename = "createdDate", default)]
    created_date: Option<String>,
    #[serde(rename = "translationTeams", default)]
    translation_teams: Option<Vec<Tags>>,
}

impl ChaptersListDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_slug: &str, age: Option<&str>) -> SChapter {
        let volume = number_text(self.volume_order);
        let chapter = number_text(self.number);
        let name = if self.name.contains("Розділ") {
            format!("Том {volume} {}", self.name)
        } else {
            format!("Том {volume} Розділ {chapter} {}", self.name)
        };
        let time = self
            .updated_date
            .as_deref()
            .or(self.created_date.as_deref())
            .unwrap_or("");
        SChapter {
            url: format!("{}/{manga_slug}", self.slug),
            name,
            volume: Some(self.volume_order.trunc().to_string()),
            number: Some(chapter),
            scanlators: self
                .translation_teams
                .iter()
                .flatten()
                .map(|t| t.name.clone())
                .collect(),
            stats: ext_common::api::ChapterStats {
                views: self.views,
                likes: self.likes,
            },
            chapter_number: self.number,
            scanlator: self.translation_teams.as_ref().map(|teams| {
                teams
                    .iter()
                    .map(|team| team.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            date_upload: chrono::DateTime::parse_from_rfc3339(time)
                .map_or(0, |date| date.timestamp_millis()),
            memo: memo([("age", json!(age))]),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponseList {
    pub pages: Vec<ResponseImage>,
}

#[derive(Deserialize)]
pub(crate) struct ResponseImage {
    #[serde(rename = "blobName")]
    pub blob_name: String,
    #[serde(rename = "pageNumber")]
    pub page_number: i32,
}

fn memo<const N: usize>(pairs: [(&str, Value); N]) -> Map<String, Value> {
    pairs
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn manga_type(kind: Option<&str>) -> &'static str {
    match kind {
        Some("Manga") => "Манґа",
        Some("Manhwa") => "Манхва",
        Some("Manhua") => "Маньхва",
        Some("Oneshot") => "Ваншот",
        Some("Webcomic") => "Вебкомікс",
        Some("Doujinshi") => "Доджінші",
        Some("Extra") => "Екстра",
        Some("Comics") => "Комікс",
        Some("Malyopys") => "Мальопис",
        _ => "ЧЗХ",
    }
}

fn age_bracket(kind: &str) -> Option<&'static str> {
    match kind {
        "FitForAll" => Some("0+"),
        "ThirteenPlus" => Some("13+"),
        "SixteenPlus" => Some("16+"),
        "AdultsOnly" => Some("18+"),
        _ => None,
    }
}

fn join_people(people: Option<&[Person]>) -> Option<String> {
    people
        .map(|people| {
            people
                .iter()
                .map(|person| {
                    format!(
                        "{} {}",
                        person.first_name.as_deref().unwrap_or(""),
                        person.last_name.as_deref().unwrap_or("")
                    )
                    .trim()
                    .to_owned()
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|joined| !joined.is_empty())
}

fn number(value: i32) -> String {
    value.to_string()
}

fn fixed(value: f32, precision: usize) -> String {
    let value = f64::from(value);
    format!("{value:.precision$}").replace('.', ",")
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter and volume numbers are small integers on this site"
)]
fn number_text(value: f32) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_description_and_genre() {
        let dto: SMangaDto = serde_json::from_value(serde_json::json!({
            "name": "T",
            "coverImageUrl": "c",
            "description": "D",
            "slug": "s",
            "authors": [{"firstName": "Kim", "lastName": "Roa"}],
            "artists": [],
            "mangaType": "Manhwa",
            "ageBracket": "FitForAll",
            "genres": [{"name": "Романтика"}],
            "tags": [],
            "translationStatus": "Active",
            "averageRating": 4.95,
            "votesCount": 70,
            "bookmarksCount": 435,
            "englishName": "EN"
        }))
        .expect("dto");
        let manga = dto.to_smanga();
        assert_eq!(
            manga.description.as_deref(),
            Some("D\n\nАльтернативні назви: EN\nРейтинг: 4,95/5 (70), В закладках: 435")
        );
        assert_eq!(manga.genre.as_deref(), Some("0+, Манхва, Романтика"));
        assert_eq!(manga.author.as_deref(), Some("Kim Roa"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.status, 1);
    }

    #[test]
    fn null_description_prints_null() {
        let dto: SMangaDto = serde_json::from_value(serde_json::json!({
            "name": "T",
            "coverImageUrl": "c",
            "slug": "s"
        }))
        .expect("dto");
        assert!(
            dto.to_smanga()
                .description
                .as_deref()
                .unwrap_or_default()
                .starts_with("null")
        );
    }

    #[test]
    fn chapter_url_and_name() {
        let chapter: ChaptersListDto = serde_json::from_value(serde_json::json!({
            "name": "",
            "slug": "tom-1-rozdil-0",
            "volumeOrder": 1.0,
            "number": 0.0,
            "createdDate": "2026-01-26T14:25:23.35351+00:00",
            "translationTeams": [{"name": "Chimu team "}]
        }))
        .expect("chapter");
        let parsed = chapter.to_schapter("manga", Some("FitForAll"));
        assert_eq!(parsed.url, "tom-1-rozdil-0/manga");
        assert_eq!(parsed.name, "Том 1 Розділ 0 ");
        assert_eq!(parsed.scanlator.as_deref(), Some("Chimu team "));
        assert_eq!(parsed.chapter_number, 0.0);
        assert_eq!(parsed.memo.get("age"), Some(&json!("FitForAll")));
        assert!(parsed.date_upload > 0);
    }

    #[test]
    fn number_text_drops_the_fraction() {
        assert_eq!(number_text(218.0), "218");
        assert_eq!(number_text(2.5), "2.5");
    }
}
