use ext_common::api::{SChapter, SManga};

use crate::markdown::MarkdownDescription;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesDto {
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
    pub fn is_manga(&self) -> bool {
        self.kind == "MANGA"
    }

    pub fn key(&self) -> String {
        self.api_id.unwrap_or(self.id).to_string()
    }

    pub fn view_count(&self) -> i64 {
        self.view_count
    }

    pub fn matches(&self, query: &str) -> bool {
        let needle = query.to_lowercase();
        std::iter::once(&self.title)
            .chain(self.title_tr.iter())
            .chain(self.synonyms.iter())
            .any(|value| value.to_lowercase().contains(&needle))
    }

    pub fn first_episode(&self) -> Option<&EpisodeNumberDto> {
        self.episodes.first()
    }

    pub fn to_s_manga(&self) -> SManga {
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
pub struct EpisodeNumberDto {
    episode_num: f64,
}

impl EpisodeNumberDto {
    pub fn number(&self) -> String {
        number_string(self.episode_num)
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterDataDto {
    #[serde(default)]
    pub manga_pages: Vec<PageDto>,
    pub series: SeriesDetailsDto,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageDto {
    pub image_url: String,
    pub page_order: i64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesDetailsDto {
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

    pub fn to_s_manga(&self) -> SManga {
        let shown = shown_title(
            self.display_title.as_deref(),
            &self.title,
            self.title_tr.as_deref(),
        );
        SManga {
            url: format!("/detay/{}", self.path_key()),
            title: Some(shown.clone()),
            thumbnail_url: self.cover_image.clone(),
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

    pub fn to_s_chapters(&self) -> Vec<SChapter> {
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
pub struct EpisodeDto {
    episode_num: f64,
    title: Option<String>,
    translator: Option<String>,
    created_at: Option<String>,
}

impl EpisodeDto {
    fn to_s_chapter(&self, path_key: &str) -> SChapter {
        let number = number_string(self.episode_num);
        #[expect(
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
