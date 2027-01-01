use ext_common::api::{SChapter, SManga};

use crate::markdown::MarkdownDescription;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    id: i64,
    api_id: Option<i64>,
    title: String,
    title_tr: Option<String>,
    display_title: Option<String>,
    slug: String,
    cover_image: Option<String>,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    synonyms: Vec<String>,
    #[serde(default)]
    view_count: i64,
    #[serde(default)]
    episodes: Vec<EpisodeNumberDto>,
}

impl SeriesDto {
    pub(crate) fn is_manga(&self) -> bool {
        self.kind == "MANGA"
    }

    pub(crate) fn key(&self) -> String {
        self.api_id.unwrap_or(self.id).to_string()
    }

    pub(crate) fn view_count(&self) -> i64 {
        self.view_count
    }

    pub(crate) fn matches(&self, query: &str) -> bool {
        let needle = query.to_lowercase();
        std::iter::once(&self.title)
            .chain(self.title_tr.iter())
            .chain(self.synonyms.iter())
            .any(|value| value.to_lowercase().contains(&needle))
    }

    pub(crate) fn first_episode(&self) -> Option<&EpisodeNumberDto> {
        self.episodes.first()
    }

    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: format!("/detay/{}-{}", self.slug, self.key()),
            title: Some(shown_title(
                self.display_title.as_deref(),
                &self.title,
                self.title_tr.as_deref(),
            )),
            thumbnail_url: self.cover_image.clone(),
            ..SManga::default()
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeNumberDto {
    episode_num: f64,
}

impl EpisodeNumberDto {
    pub(crate) fn number(&self) -> String {
        number_string(self.episode_num)
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDataDto {
    #[serde(default)]
    pub manga_pages: Vec<PageDto>,
    pub series: SeriesDetailsDto,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageDto {
    pub image_url: String,
    pub page_order: i64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDetailsDto {
    id: i64,
    api_id: Option<i64>,
    title: String,
    title_tr: Option<String>,
    display_title: Option<String>,
    slug: String,
    description: Option<String>,
    cover_image: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
    #[serde(default)]
    synonyms: Vec<String>,
    score: Option<f64>,
    #[serde(default)]
    episodes: Vec<EpisodeDto>,
}

impl SeriesDetailsDto {
    fn path_key(&self) -> String {
        format!("{}-{}", self.slug, self.api_id.unwrap_or(self.id))
    }

    pub(crate) fn to_s_manga(&self) -> SManga {
        let shown = shown_title(
            self.display_title.as_deref(),
            &self.title,
            self.title_tr.as_deref(),
        );
        SManga {
            url: format!("/detay/{}", self.path_key()),
            title: Some(shown.clone()),
            thumbnail_url: self.cover_image.clone(),
            genres: self.genres.clone(),
            rating: self
                .score
                .and_then(|score| ext_common::metadata::rating_from_scale(score, 100.0, None)),
            alt_titles: std::iter::once(&self.title)
                .chain(self.title_tr.iter())
                .chain(&self.synonyms)
                .filter(|t| **t != shown)
                .cloned()
                .collect(),
            trackers: self
                .api_id
                .map(|id| (ext_common::api::MangaTracker::AniList, id.to_string()))
                .into_iter()
                .collect(),
            genre: Some(self.genres.join(", ")).filter(|genre| !genre.is_empty()),
            status: match self.status.as_deref() {
                Some("RELEASING") => 1,
                Some("FINISHED") => 2,
                Some("HIATUS") => 6,
                Some("CANCELLED") => 5,
                _ => 0,
            },
            description: MarkdownDescription::builder()
                .rating(self.score, 100, None)
                .description(self.description.as_deref())
                .alt_titles(
                    std::iter::once(self.title.as_str())
                        .chain(self.title_tr.as_deref())
                        .chain(self.synonyms.iter().map(String::as_str))
                        .filter(|title| *title != shown),
                )
                .build(),
            ..SManga::default()
        }
    }

    pub(crate) fn to_s_chapters(&self) -> Vec<SChapter> {
        let path_key = self.path_key();
        self.episodes
            .iter()
            .rev()
            .map(|episode| episode.to_s_chapter(&path_key))
            .collect()
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeDto {
    episode_num: f64,
    title: Option<String>,
    translator: Option<String>,
    created_at: Option<String>,
}

impl EpisodeDto {
    fn to_s_chapter(&self, path_key: &str) -> SChapter {
        let number = number_string(self.episode_num);
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.episode_num as f32;
        SChapter {
            url: format!("/oku/{path_key}/{number}"),
            name: self
                .title
                .clone()
                .unwrap_or_else(|| format!("Bölüm {number}")),
            chapter_number,
            number: Some(ext_common::metadata::chapter_number_string(
                self.episode_num,
            )),
            scanlators: self.translator.iter().cloned().collect(),
            scanlator: self.translator.clone(),
            date_upload: self
                .created_at
                .as_deref()
                .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            ..SChapter::default()
        }
    }
}

fn shown_title<'a>(
    display_title: Option<&str>,
    title: &'a str,
    title_tr: Option<&'a str>,
) -> String {
    match (display_title, title_tr) {
        (Some("TURKISH"), Some(turkish)) => turkish.to_owned(),
        _ => title.to_owned(),
    }
}

fn number_string(value: f64) -> String {
    let text = value.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}
