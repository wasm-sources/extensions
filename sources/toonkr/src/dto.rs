use ext_common::api::{
    ContentRating, ExtraInfo, MangaRating, MangaStats, ReadingMode, SChapter, SManga,
    STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

#[derive(Deserialize)]
pub(crate) struct BrowseDto {
    #[serde(default)]
    pub(crate) items: Vec<SeriesDto>,
    #[serde(default)]
    pub(crate) total: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    slug: String,
    title: String,
    cover: String,
    status: String,
    synopsis: Option<String>,
    alt_titles: Option<String>,
    views: Option<i64>,
    #[serde(default)]
    library_count: i64,
    rating_avg: Option<f64>,
    #[serde(default)]
    rating_count: i32,
    source_rating: Option<f64>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    people: Vec<PersonDto>,
    #[serde(rename = "type")]
    kind: Option<String>,
    year: Option<i32>,
}

impl SeriesDto {
    pub(crate) fn to_smanga(&self, base_url: &str, initialized: bool) -> SManga {
        let thumbnail_url = Url::parse(base_url)
            .ok()
            .and_then(|base| base.join(&self.cover).ok())
            .map(String::from);
        let alt_titles = self.alt_titles.as_deref().map_or_else(Vec::new, |raw| {
            raw.split('/')
                .map(str::trim)
                .filter(|item| !item.is_empty() && *item != "Updating")
                .map(str::to_owned)
                .collect()
        });
        let description = self.synopsis.as_deref().and_then(|html| {
            let mut builder = MarkdownDescription::default();
            builder.description_html(html, "", false);
            builder.build()
        });
        let rating = rating_of(self.rating_avg, Some(self.rating_count))
            .or_else(|| rating_of(self.source_rating, None));
        let extra_info = self
            .year
            .map(|year| ExtraInfo {
                label: "Année".to_owned(),
                value: year.to_string(),
            })
            .into_iter()
            .collect();
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url,
            artist: of_role(&self.people, "artiste"),
            author: of_role(&self.people, "auteur"),
            description,
            genre: None,
            status: map_status(&self.status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized,
            memo: Map::new(),
            alt_titles,
            original_language: self
                .kind
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            content_rating: Some(ContentRating::Adults),
            rating,
            genres: self.genres.clone(),
            extra_info,
            stats: MangaStats {
                views: self.views,
                likes: None,
                followers: Some(self.library_count),
            },
            reading_mode: Some(ReadingMode::LongStrip),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PersonDto {
    role: String,
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i64,
    number: Option<String>,
    title: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        let name = self
            .title
            .clone()
            .unwrap_or_else(|| format!("Chapitre {}", self.number.as_deref().unwrap_or_default()));
        let parsed = self
            .number
            .as_deref()
            .and_then(|value| value.parse::<f64>().ok());
        let chapter_number = parsed.map_or(-1.0, f64_to_f32);
        SChapter {
            url: self.id.to_string(),
            name,
            chapter_number,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            number: Some(chapter_number_string(parsed.unwrap_or(f64::NAN))),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterRefDto {
    pub(crate) series_slug: String,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub(crate) url: String,
}

#[derive(Deserialize)]
pub(crate) struct CategoriesDto {
    #[serde(default)]
    pub(crate) items: Vec<CategoryDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct CategoryDto {
    pub(crate) name: String,
    pub(crate) genre: String,
}

fn of_role(people: &[PersonDto], role: &str) -> Option<String> {
    let joined = people
        .iter()
        .filter(|person| person.role == role)
        .map(|person| person.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.trim().is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn map_status(status: &str) -> i32 {
    match status {
        "OnGoing" => STATUS_ONGOING,
        "Completed" => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn rating_of(value: Option<f64>, votes: Option<i32>) -> Option<MangaRating> {
    let raw = value?;
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    let count = votes.filter(|count| *count > 0);
    rating_from_scale(raw, 5.0, count)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "Source API represents chapter_number as f32"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}
