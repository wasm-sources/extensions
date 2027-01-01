use serde::Deserialize;

pub(crate) const CDN_URL: &str = "https://cdn.lemoon.io";

#[derive(Deserialize)]
pub(crate) struct PageDto<T> {
    pub items: Vec<T>,
    #[serde(rename = "page_number")]
    page_number: i32,
    #[serde(rename = "page_last_number")]
    page_last_number: i32,
}

impl<T> PageDto<T> {
    pub(crate) fn has_next_page(&self) -> bool {
        self.page_number < self.page_last_number
    }
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    category: String,
    name: String,
}

impl ImageDto {
    pub(crate) fn url(&self) -> String {
        format!("{CDN_URL}/{}/{}", self.category, self.name)
    }
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    #[serde(rename = "public_id")]
    public_id: String,
    title: String,
    #[serde(rename = "cover_image")]
    cover_image: Option<ImageDto>,
}

impl ComicDto {
    pub(crate) fn into_parts(self) -> (String, String, Option<String>) {
        (
            self.public_id,
            self.title,
            self.cover_image.as_ref().map(ImageDto::url),
        )
    }
}

#[derive(Deserialize)]
pub(crate) struct ComicDetailsDto {
    #[serde(rename = "public_id")]
    public_id: String,
    title: String,
    description: Option<String>,
    status: String,
    locale: String,
    #[serde(rename = "cover_image")]
    cover_image: Option<ImageDto>,
    comic: ComicInfoDto,
}

impl ComicDetailsDto {
    pub(crate) fn public_id(&self) -> &str {
        &self.public_id
    }

    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    pub(crate) fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub(crate) fn status(&self) -> &str {
        &self.status
    }

    pub(crate) fn locale(&self) -> &str {
        &self.locale
    }

    pub(crate) fn cover_url(&self) -> Option<String> {
        self.cover_image.as_ref().map(ImageDto::url)
    }

    pub(crate) fn author(&self) -> Option<String> {
        self.comic.created_by.profile.as_ref()?.display_name.clone()
    }

    pub(crate) fn categories(&self) -> &[String] {
        &self.comic.categories
    }
}

#[derive(Deserialize)]
pub(crate) struct ComicInfoDto {
    categories: Vec<String>,
    #[serde(rename = "created_by")]
    created_by: CreatorDto,
}

#[derive(Deserialize)]
pub(crate) struct CreatorDto {
    profile: Option<ProfileDto>,
}

#[derive(Deserialize)]
pub(crate) struct ProfileDto {
    #[serde(rename = "display_name")]
    display_name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct EpisodeDto {
    #[serde(rename = "public_id")]
    public_id: String,
    #[serde(rename = "comic_translation")]
    comic_id: String,
    title: String,
    position: i32,
    #[serde(rename = "published_at")]
    published_at: Option<String>,
    #[serde(rename = "is_locked")]
    is_locked: bool,
    #[serde(rename = "is_member_locked")]
    is_member_locked: bool,
    #[serde(rename = "is_mature")]
    is_mature: bool,
}

pub(crate) struct Episode {
    pub url: String,
    pub name: String,
    pub number: f32,
    pub date_upload: i64,
    pub locked: bool,
    pub mature: bool,
}

impl EpisodeDto {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    pub(crate) fn into_episode(self) -> Episode {
        let guarded = self.is_locked || self.is_member_locked || self.is_mature;
        Episode {
            url: format!("/series/{}/{}", self.comic_id, self.public_id),
            name: if guarded {
                format!("🔒 {}", self.title)
            } else {
                self.title
            },
            number: self.position as f32,
            date_upload: self
                .published_at
                .as_deref()
                .and_then(parse_instant)
                .unwrap_or(0),
            locked: self.is_locked || self.is_member_locked,
            mature: self.is_mature,
        }
    }
}

fn parse_instant(date: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(date)
        .ok()
        .map(|instant| instant.timestamp_millis())
}

#[derive(Deserialize)]
pub(crate) struct ContentDto {
    media: ImageDto,
}

impl ContentDto {
    pub(crate) fn into_url(self) -> String {
        self.media.url()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instant_is_parsed_with_its_offset() {
        assert_eq!(
            parse_instant("2026-11-18T01:55:34+00:00"),
            Some(1_794_966_934_000)
        );
        assert_eq!(parse_instant("not a date"), None);
    }

    #[test]
    fn a_guarded_episode_is_prefixed_with_a_lock() {
        let episode = EpisodeDto {
            public_id: "2".to_owned(),
            comic_id: "1".to_owned(),
            title: "Ep 02".to_owned(),
            position: 3,
            published_at: None,
            is_locked: false,
            is_member_locked: true,
            is_mature: false,
        }
        .into_episode();
        assert_eq!(episode.url, "/series/1/2");
        assert_eq!(episode.name, "🔒 Ep 02");
        assert_eq!(episode.number, 3.0);
        assert!(episode.locked);
        assert!(!episode.mature);
    }

    #[test]
    fn an_image_url_joins_the_cdn_the_category_and_the_name() {
        let image = ImageDto {
            category: "episode-content".to_owned(),
            name: "abc.jpg".to_owned(),
        };
        assert_eq!(image.url(), "https://cdn.lemoon.io/episode-content/abc.jpg");
    }
}
