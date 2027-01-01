use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

use crate::markdown::MarkdownDescription;

const LOCKED_PREFIX: &str = "🔒 ";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicListDto {
    pub data: Vec<ComicDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub age_rating: Option<i32>,
    #[serde(default)]
    pub is_comic_purchased: bool,
    #[serde(default)]
    pub genres: Vec<NameDto>,
    #[serde(default)]
    pub tags: Vec<NameDto>,
    #[serde(default)]
    pub images: Vec<ImageDto>,
    #[serde(default)]
    pub episodes: Vec<EpisodeDto>,
}

impl ComicDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let genre = self
            .genres
            .iter()
            .map(|genre| genre.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: self
                .images
                .iter()
                .find(|image| image.kind == "thumbnail" && image.size == "original")
                .map(|image| image.url.clone()),
            genre: (!genre.is_empty()).then_some(genre),
            description: description(self),
            status: match self.status.as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                _ => 0,
            },
            extra_info: extra_info(self),
            content_rating: self.age_rating.map(|age| {
                if age < 13 {
                    ext_common::api::ContentRating::Everyone
                } else if age < 16 {
                    ext_common::api::ContentRating::Teen
                } else if age < 18 {
                    ext_common::api::ContentRating::Mature
                } else {
                    ext_common::api::ContentRating::Adults
                }
            }),
            ..SManga::default()
        }
    }

    pub(crate) fn to_schapters(&self, hide_locked: bool) -> Vec<SChapter> {
        let mut chapters: Vec<SChapter> = self
            .episodes
            .iter()
            .filter(|episode| !episode.coming_soon)
            .filter_map(|episode| {
                let locked = episode.access_type != "free"
                    && !episode.is_purchased
                    && !self.is_comic_purchased;
                if locked && hide_locked {
                    None
                } else {
                    Some(episode.to_schapter(&self.slug, locked))
                }
            })
            .collect();
        chapters.reverse();
        chapters
    }
}

fn extra_info(comic: &ComicDto) -> Vec<ext_common::api::ExtraInfo> {
    let mut out = Vec::new();
    let tags: Vec<String> = comic
        .tags
        .iter()
        .map(|tag| tag.name.replace('_', " "))
        .collect();
    if !tags.is_empty() {
        out.push(ext_common::api::ExtraInfo {
            label: "Tags".to_owned(),
            value: tags.join(", "),
        });
    }
    if let Some(age_rating) = comic.age_rating {
        out.push(ext_common::api::ExtraInfo {
            label: "Age rating".to_owned(),
            value: format!("{age_rating}+"),
        });
    }
    out
}

fn description(comic: &ComicDto) -> Option<String> {
    let mut builder = MarkdownDescription::new();
    builder.description(comic.description.as_deref());
    let tags: Vec<String> = comic
        .tags
        .iter()
        .map(|tag| tag.name.replace('_', " "))
        .collect();
    builder.field("Tags", Some(&tags.join(", ")));
    let age_rating = comic.age_rating.map(|rating| format!("{rating}+"));
    builder.field("Age rating", age_rating.as_deref());
    builder.build()
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub episode_name: Option<String>,
    #[serde(default)]
    pub episode_number: Option<f64>,
    pub access_type: String,
    #[serde(default)]
    pub is_purchased: bool,
    #[serde(default)]
    pub coming_soon: bool,
    #[serde(default)]
    pub scheduled_publish_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

impl EpisodeDto {
    pub(crate) fn to_schapter(&self, comic_slug: &str, locked: bool) -> SChapter {
        let mut full_name = self.title.clone();
        if let Some(episode_name) = self.episode_name.as_deref()
            && !episode_name.trim().is_empty()
        {
            full_name.push_str(": ");
            full_name.push_str(episode_name);
        }
        let name = if locked {
            format!("{LOCKED_PREFIX}{full_name}")
        } else {
            full_name
        };
        SChapter {
            url: format!("/comics/{comic_slug}/{}/", self.slug),
            name,
            chapter_number: to_f32(self.episode_number),
            number: self
                .episode_number
                .map(ext_common::metadata::chapter_number_string),
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::default()
            },
            date_upload: crate::date::parse_instant(
                self.scheduled_publish_at
                    .as_deref()
                    .or(self.created_at.as_deref()),
            ),
            ..SChapter::default()
        }
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn to_f32(value: Option<f64>) -> f32 {
    value.map_or(-1.0, |number| number as f32)
}

#[derive(Deserialize)]
pub(crate) struct EpisodePagesDto {
    #[serde(default)]
    pub panels: Vec<PanelDto>,
}

#[derive(Deserialize)]
pub(crate) struct PanelDto {
    pub index: i32,
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    pub kind: String,
    pub size: String,
    pub url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comic(episodes: Vec<EpisodeDto>, purchased: bool) -> ComicDto {
        ComicDto {
            slug: "coat-check-night".to_owned(),
            title: "  Coat Check Night  ".to_owned(),
            description: Some("A quiet mystery.".to_owned()),
            status: Some("ongoing".to_owned()),
            age_rating: Some(14),
            is_comic_purchased: purchased,
            genres: vec![
                NameDto {
                    name: "Comedy".to_owned(),
                },
                NameDto {
                    name: "Drama".to_owned(),
                },
            ],
            tags: vec![NameDto {
                name: "late_sexual_bloomer".to_owned(),
            }],
            images: vec![
                ImageDto {
                    kind: "thumbnail".to_owned(),
                    size: "thumbnail".to_owned(),
                    url: "https://cdn/thumb.webp".to_owned(),
                },
                ImageDto {
                    kind: "thumbnail".to_owned(),
                    size: "original".to_owned(),
                    url: "https://cdn/full.webp".to_owned(),
                },
            ],
            episodes,
        }
    }

    fn episode(number: f64, access: &str) -> EpisodeDto {
        EpisodeDto {
            slug: format!("episode-{number}"),
            title: format!("Episode {number}"),
            episode_name: Some(String::new()),
            episode_number: Some(number),
            access_type: access.to_owned(),
            is_purchased: false,
            coming_soon: false,
            scheduled_publish_at: None,
            created_at: Some("2026-09-09T00:00:00.000Z".to_owned()),
        }
    }

    #[test]
    fn manga_fields_follow_the_source() {
        let manga = comic(Vec::new(), false).to_smanga();
        assert_eq!(manga.url, "coat-check-night");
        assert_eq!(manga.title.as_deref(), Some("Coat Check Night"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://cdn/full.webp")
        );
        assert_eq!(manga.genre.as_deref(), Some("Comedy, Drama"));
        assert_eq!(manga.status, 1);
        assert_eq!(
            manga.description.as_deref(),
            Some("A quiet mystery.\n\n**Tags:** late sexual bloomer · **Age rating:** 14+")
        );
    }

    #[test]
    fn locked_episodes_are_hidden_only_when_asked() {
        let episodes = vec![episode(1.0, "free"), episode(2.0, "paid")];
        let hidden = comic(episodes.clone(), false).to_schapters(true);
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden.first().unwrap().name, "Episode 1");
        let kept = comic(episodes, false).to_schapters(false);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept.first().unwrap().name, "🔒 Episode 2");
        assert_eq!(
            kept.first().unwrap().url,
            "/comics/coat-check-night/episode-2/"
        );
        assert!((kept.first().unwrap().chapter_number - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn purchased_comics_unlock_their_episodes() {
        let chapters = comic(vec![episode(1.0, "paid")], true).to_schapters(true);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "Episode 1");
    }

    #[test]
    fn coming_soon_episodes_are_skipped() {
        let mut pending = episode(3.0, "free");
        pending.coming_soon = true;
        let chapters = comic(vec![pending, episode(1.0, "free")], false).to_schapters(false);
        assert_eq!(chapters.len(), 1);
        assert_eq!(
            chapters.first().unwrap().url,
            "/comics/coat-check-night/episode-1/"
        );
    }
}
