use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ChapterThumbnail, ContentRating, MangaRating, MangaStats, SChapter, SManga,
    UpdateStrategy,
};
use ext_common::metadata::comic_type_language;
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaList {
    pub mangas: Vec<MangaDto>,
    pub total: i32,
    pub page: i32,
    pub page_size: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub alternative_titles: Option<Vec<String>>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub cover_image: Option<String>,
    #[serde(rename = "type", default)]
    pub manga_type: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub demographic: Option<String>,
    pub is_adult: bool,
    rating: Option<f64>,
    total_views: Option<i64>,
}

impl MangaDto {
    pub(crate) fn into_smanga(self) -> SManga {
        let kind = self.manga_type.as_deref().unwrap_or_default();
        let label = match kind {
            "manga" => Some("Manga"),
            "manhua" => Some("Manhua"),
            "oneshot" => Some("One-shot"),
            _ => None,
        };
        let genres: Vec<_> = label
            .into_iter()
            .map(str::to_owned)
            .chain(self.demographic.as_deref().map(capitalize_first))
            .chain(self.is_adult.then(|| "+18".to_owned()))
            .chain(self.genres.unwrap_or_default())
            .collect();
        let rating = self.rating.filter(|r| *r > 0.0).map(|r| {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "rating rounded to a whole percentage"
            )]
            let score = (r * 10.0).round() as i32;
            MangaRating::clamped(score, None)
        });
        SManga {
            description: description(self.description, rating.as_ref(), self.total_views),
            rating,
            stats: MangaStats {
                views: self.total_views,
                ..MangaStats::default()
            },
            content_rating: self.is_adult.then_some(ContentRating::Adults),
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover_image,
            author: self.author,
            alt_titles: self.alternative_titles.unwrap_or_default(),

            genre: Some(genres.join(", ")),
            genres,
            status: parse_status(self.status.as_deref()),
            update_strategy: if kind == "oneshot" {
                UpdateStrategy::OnlyFetchOnce
            } else {
                UpdateStrategy::AlwaysUpdate
            },
            original_language: comic_type_language(kind).map(str::to_owned),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    pub chapters: Vec<ChapterDto>,
    pub manga: MangaDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    slug: String,
    number: f32,
    title: Option<String>,
    group_names: Vec<String>,
    versions: Vec<Version>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    id: String,
    contributor_group_names: Value,
    published_at: Option<String>,
    spoiler_image: Option<String>,
    views: Option<i64>,
}

impl ChapterDto {
    pub(crate) fn into_chapters(self, manga_slug: &str) -> Vec<SChapter> {
        let mut name = format!("Capítulo {}", self.number);
        if let Some(title) = self.title.filter(|t| !t.is_empty()) {
            name.push_str(": ");
            name.push_str(&title);
        }
        self.versions
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let mut url = format!("{manga_slug}/{}", self.slug);
                let mut memo = Map::new();
                if i == 0 {
                    memo.insert("scan".into(), Value::String(v.id));
                } else {
                    url.push_str("?scan=");
                    url.push_str(&v.id);
                }
                let scanlators = v.contributor_group_names.as_array().map_or_else(
                    || self.group_names.clone(),
                    |a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    },
                );
                SChapter {
                    url,
                    name: name.clone(),
                    chapter_number: self.number,
                    scanlator: (!scanlators.is_empty()).then(|| scanlators.join(", ")),
                    scanlators,
                    number: Some(self.number.to_string()),
                    thumbnail: v
                        .spoiler_image
                        .and_then(|url| ChapterThumbnail::clamped(url, 1.0)),
                    stats: ChapterStats {
                        views: v.views,
                        ..ChapterStats::default()
                    },
                    date_upload: v
                        .published_at
                        .as_deref()
                        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                        .map_or(0, |t| t.timestamp_millis()),
                    memo,
                    ..SChapter::default()
                }
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPages {
    pub pages: Vec<String>,
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => {
            let mut out: String = first.to_uppercase().collect();
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

fn parse_status(text: Option<&str>) -> i32 {
    match text.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("paused") => 6,
        _ => 0,
    }
}

fn description(
    text: Option<String>,
    rating: Option<&MangaRating>,
    views: Option<i64>,
) -> Option<String> {
    let mut info = Vec::new();
    if let Some(rating) = rating {
        let halves = usize::try_from((rating.score + 4) / 10).unwrap_or_default();
        info.push(format!(
            "{}{}{} {}",
            "★".repeat(halves / 2),
            "✬".repeat(halves % 2),
            "☆".repeat(5 - halves.div_ceil(2)),
            f64::from(rating.score) / 10.0
        ));
    }
    if let Some(count) = views {
        let mut digits = count.to_string();
        for i in (1..digits.len()).rev().skip(2).step_by(3) {
            digits.insert(i, ',');
        }
        info.push(format!("👁 {digits}"));
    }
    let text = text
        .filter(|s| !s.is_empty() && s != "Sin descripción.")
        .map(|s| ext_common::markdown::escape_markdown(s.trim()));
    if info.is_empty() {
        return text;
    }
    Some(
        std::iter::once(info.join("\n"))
            .chain(text)
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

#[derive(Clone, Deserialize)]
pub(crate) struct ScanDto {
    pub slug: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ScanPageDto {
    pub projects: Vec<ProjectDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectDto {
    slug: String,
    title: String,
    #[serde(default)]
    cover_image: Option<String>,
}

impl ProjectDto {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover_image,
            ..SManga::default()
        }
    }
}
