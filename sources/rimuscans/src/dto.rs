use ext_common::api::{
    ChapterThumbnail, ContentAccess, ContentRating, ExternalLink, MangaStats, ReadingMode,
    SChapter, SManga, UpdateStrategy,
};
use ext_common::markdown::escape_markdown;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use serde::{Deserialize, Serialize};
use url::Url;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_DROPPED: i32 = 7;

pub(crate) fn to_absolute_url(raw: &str, base_url: &str) -> String {
    Url::parse(base_url)
        .ok()
        .and_then(|base| base.join(raw).ok())
        .map_or_else(|| raw.to_owned(), |url| url.to_string())
}

#[derive(Deserialize)]
pub(crate) struct SeriesListDto {
    #[serde(default)]
    pub(crate) series: Vec<SeriesEntryDto>,
    #[serde(default)]
    pub(crate) has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct SeriesEntryDto {
    slug: String,
    title: String,
    cover_url: String,
    views: Option<i64>,
}

impl SeriesEntryDto {
    pub(crate) fn into_smanga(self, base_url: &str) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title),
            thumbnail_url: Some(to_absolute_url(&self.cover_url, base_url)),
            stats: MangaStats {
                views: self.views,
                ..MangaStats::default()
            },
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct GenresDto {
    #[serde(default)]
    pub(crate) genres: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct HomeDto {
    #[serde(default)]
    pub(crate) sorties: Vec<HomeEntryDto>,
}

#[derive(Deserialize)]
pub(crate) struct HomeEntryDto {
    slug: String,
    titre: String,
    cover: String,
    #[serde(default)]
    chapitres: Vec<HomeChapterDto>,
}

impl HomeEntryDto {
    pub(crate) fn last_release(&self) -> String {
        self.chapitres
            .iter()
            .filter_map(|chapter| chapter.date.as_deref())
            .max()
            .unwrap_or_default()
            .to_owned()
    }

    pub(crate) fn into_smanga(self, base_url: &str) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.titre),
            thumbnail_url: Some(to_absolute_url(&self.cover, base_url)),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct HomeChapterDto {
    date: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SerieWrapperDto {
    texte: Option<String>,
    serie: SerieDto,
}

impl SerieWrapperDto {
    pub(crate) fn into_smanga(self, base_url: &str, note: Option<&NoteDto>) -> SManga {
        let mut genres = Vec::new();
        if let Some(label) = self.serie.type_label() {
            genres.push(label);
        }
        genres.extend(self.serie.genres.iter().map(|genre| genre.nom.clone()));
        let genre = if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        };
        let description = self
            .texte
            .as_deref()
            .map(escape_markdown)
            .filter(|text| !text.trim().is_empty());
        let rating = note.and_then(|item| {
            item.moyenne
                .and_then(|avg| rating_from_scale(avg, 5.0, item.nombre))
        });
        let external_links = self
            .serie
            .externe
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .map(|url| ExternalLink {
                label: "Patreon".to_owned(),
                url: url.to_owned(),
                language: None,
            })
            .into_iter()
            .collect();
        SManga {
            url: format!("/manga/{}", self.serie.slug),
            title: Some(self.serie.title.clone()),
            alt_titles: self.serie.alternative_titles.clone(),
            thumbnail_url: Some(to_absolute_url(&self.serie.cover, base_url)),
            banner: self
                .serie
                .banner
                .as_deref()
                .map(|url| to_absolute_url(url, base_url)),
            author: self
                .serie
                .author
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            artist: self
                .serie
                .artist
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            description,
            genre,
            status: self.serie.status_value(),
            original_language: self
                .serie
                .media_type
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            reading_mode: self.serie.reading_mode(),
            content_rating: if self.serie.is_adult {
                Some(ContentRating::Adults)
            } else {
                None
            },
            rating,
            external_links,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SerieDto {
    slug: String,
    title: String,
    #[serde(default)]
    alternative_titles: Vec<String>,
    cover: String,
    banner: Option<String>,
    #[serde(rename = "type")]
    media_type: Option<String>,
    status: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    externe: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    is_adult: bool,
}

impl SerieDto {
    fn type_label(&self) -> Option<String> {
        let raw = self.media_type.as_deref()?;
        Some(match raw.to_lowercase().as_str() {
            "webtoon" | "manhwa" => "Manhwa".to_owned(),
            "manhua" => "Manhua".to_owned(),
            "manga" => "Manga".to_owned(),
            _ => raw.to_owned(),
        })
    }

    fn status_value(&self) -> i32 {
        match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => STATUS_ONGOING,
            Some("completed") => STATUS_COMPLETED,
            Some("hiatus") => STATUS_ON_HIATUS,
            Some("cancelled") => STATUS_CANCELLED,
            Some("dropped") => STATUS_DROPPED,
            _ => STATUS_UNKNOWN,
        }
    }

    fn reading_mode(&self) -> Option<ReadingMode> {
        match self.media_type.as_deref().map(str::to_lowercase).as_deref() {
            Some("webtoon" | "manhwa" | "manhua") => Some(ReadingMode::LongStrip),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    nom: String,
}

#[derive(Deserialize)]
pub(crate) struct NoteDto {
    moyenne: Option<f64>,
    nombre: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NextChapterDto {
    pub(crate) numero: f64,
    titre: Option<String>,
    #[serde(default)]
    date: i64,
    vignette: Option<String>,
    #[serde(default)]
    pub(crate) avance: bool,
    pub(crate) gratuit_le: Option<i64>,
}

impl NextChapterDto {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "chapter numbers fit within f32"
    )]
    pub(crate) fn into_schapter(
        self,
        manga_slug: &str,
        scanlator: &str,
        base_url: &str,
        content_access: ContentAccess,
    ) -> SChapter {
        let num_str = chapter_number_string(self.numero);
        let name = self.build_name(&num_str);
        SChapter {
            url: format!("/read/{manga_slug}/{num_str}"),
            name,
            chapter_number: self.numero as f32,
            number: Some(num_str),
            date_upload: self.date,
            scanlator: Some(scanlator.to_owned()),
            scanlators: vec![scanlator.to_owned()],
            thumbnail: self.vignette.map(|url| ChapterThumbnail {
                url: to_absolute_url(&url, base_url),
                aspect_ratio: 202.0 / 120.0,
            }),
            content_access,
            ..Default::default()
        }
    }

    fn build_name(&self, num_str: &str) -> String {
        let base = format!("Chapitre {num_str}");
        let clean = self.titre.as_deref().map_or_default(str::trim);
        if clean.is_empty() || clean == base {
            base
        } else {
            let lower = clean.to_lowercase();
            if lower.contains("chapitre") || lower.contains("chapter") {
                clean.to_owned()
            } else {
                format!("{base} : {clean}")
            }
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    #[serde(default)]
    pub(crate) total: usize,
    pub(crate) depart: BatchDto,
    pub(crate) humain: Option<HumainDto>,
}

#[derive(Deserialize)]
pub(crate) struct BatchDto {
    pub(crate) billet: String,
    pub(crate) lot: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct HumainDto {
    pub(crate) cle: String,
    pub(crate) sujet: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct LectureRequestDto<'a> {
    pub(crate) b: &'a str,
    pub(crate) w: bool,
    pub(crate) n: bool,
    pub(crate) c: Option<&'a str>,
}

#[derive(Deserialize)]
pub(crate) struct LectureResponseDto {
    pub(crate) l: String,
}
