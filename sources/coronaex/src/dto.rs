use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct TitleResponse {
    #[serde(default, rename = "next_cursor")]
    pub next_cursor: Option<String>,
    pub resources: Vec<TitleResources>,
}

#[derive(Deserialize)]
pub(crate) struct TitleResources {
    #[serde(rename = "cover_image_url")]
    cover_image_url: String,
    id: String,
    title: String,
}

impl TitleResources {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover_image_url.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct TitleDetails {
    #[serde(default)]
    authors: Option<Vec<Author>>,
    #[serde(default)]
    copyright: Option<String>,
    #[serde(default, rename = "cover_image_url")]
    cover_image_url: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    genres: Option<Vec<Genre>>,
    id: String,
    title: String,
    #[serde(
        default,
        rename = "altTitle",
        alias = "title_alphanumeric",
        alias = "title_yomigana"
    )]
    alt_title: Option<String>,
}

impl TitleDetails {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = self
            .description
            .clone()
            .unwrap_or_else(|| "null".to_owned());
        if let Some(copyright) = &self.copyright
            && !copyright.trim().is_empty()
        {
            description.push_str("\n\n");
            description.push_str(copyright);
        }
        if let Some(alt_title) = &self.alt_title
            && !alt_title.trim().is_empty()
        {
            description.push_str("\n\nAlternative Title: ");
            description.push_str(alt_title);
        }
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            author: self.authors.as_ref().map(|authors| {
                authors
                    .iter()
                    .map(|author| format!("{}: {}", author.role, author.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            description: Some(description),
            genre: self.genres.as_ref().map(|genres| {
                genres
                    .iter()
                    .map(|genre| genre.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            thumbnail_url: self.cover_image_url.clone(),
            alt_titles: self
                .alt_title
                .as_ref()
                .filter(|value| !value.trim().is_empty())
                .cloned()
                .into_iter()
                .collect(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Author {
    pub name: String,
    pub role: String,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetails {
    #[serde(default, rename = "next_cursor")]
    pub next_cursor: Option<String>,
    pub resources: Vec<ChapterResources>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResources {
    #[serde(rename = "episode_order")]
    episode_order: i32,
    #[serde(default, rename = "episode_status")]
    episode_status: Option<String>,
    id: String,
    #[serde(rename = "published_at")]
    published_at: String,
    title: String,
}

impl ChapterResources {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.episode_status.as_deref() == Some("only_for_subscription")
    }

    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let name = if self.is_locked() {
            format!("💳 {}", self.title)
        } else {
            self.title.clone()
        };
        SChapter {
            url: self.id.clone(),
            name,
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "SChapter.chapter_number is f32 (ADR-010)"
            )]
            chapter_number: self.episode_order as f32,
            number: Some(ext_common::metadata::chapter_number_string(f64::from(
                self.episode_order,
            ))),
            content_access: if self.is_locked() {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            date_upload: parse_instant(&self.published_at),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    pub pages: Vec<ViewerPages>,
}

#[derive(Deserialize)]
pub(crate) struct ViewerPages {
    #[serde(rename = "page_image_url")]
    pub page_image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct LoginResponse {
    #[serde(rename = "id_token", alias = "idToken")]
    pub id_token: String,
    #[serde(rename = "refresh_token", alias = "refreshToken")]
    pub refresh_token: String,
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_chapters_get_a_card_prefix_and_float_number() {
        let chapter = ChapterResources {
            episode_order: 12,
            episode_status: Some("only_for_subscription".to_owned()),
            id: "1".to_owned(),
            published_at: "2024-03-29T23:30:00.000+09:00".to_owned(),
            title: "第12話".to_owned(),
        };
        let s_chapter = chapter.to_schapter();
        assert_eq!(s_chapter.name, "💳 第12話");
        assert_eq!(s_chapter.chapter_number, 12.0);
        assert_eq!(s_chapter.date_upload, 1_711_722_600_000);
        assert!(chapter.is_locked());
    }

    #[test]
    fn details_without_description_keep_the_kotlin_null_text() {
        let details = TitleDetails {
            authors: Some(vec![Author {
                name: "わかさこばと".to_owned(),
                role: "漫画".to_owned(),
            }]),
            copyright: Some("(C)X".to_owned()),
            cover_image_url: None,
            description: None,
            genres: Some(vec![Genre {
                name: "恋愛".to_owned(),
            }]),
            id: "1".to_owned(),
            title: "t".to_owned(),
            alt_title: None,
        };
        let manga = details.to_smanga();
        assert_eq!(manga.description.as_deref(), Some("null\n\n(C)X"));
        assert_eq!(manga.author.as_deref(), Some("漫画: わかさこばと"));
        assert_eq!(manga.genre.as_deref(), Some("恋愛"));
    }
}
