use chrono::DateTime;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;

use crate::filters::genre_name;
use crate::markdown;

pub(crate) const LOCK: &str = "🔒";

#[derive(Deserialize)]
pub(crate) struct ListDto<T> {
    pub data: Vec<T>,
    meta: MetaDto,
}

impl<T> ListDto<T> {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.meta.pagination.page < self.meta.pagination.page_count
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetaDto {
    pagination: PaginationDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaginationDto {
    page: i32,
    page_count: i32,
}

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToonDto {
    title: String,
    url_slug: String,
    description: Option<String>,
    author: Option<String>,
    is_complete: Option<bool>,
    image: Option<ImageDto>,
    genres: Option<Vec<GenreDto>>,
    pub episodes_count: Option<i32>,
}

impl ToonDto {
    #[must_use]
    pub(crate) fn to_s_manga(&self) -> SManga {
        let genre = self.genres.as_ref().map(|genres| {
            genres
                .iter()
                .map(|genre| genre_name(&genre.kind).to_owned())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let genre = genre.filter(|value| !value.is_empty());
        let status = match self.is_complete {
            Some(true) => 2,
            Some(false) => 1,
            None => 0,
        };
        SManga {
            url: self.url_slug.clone(),
            title: Some(self.title.clone()),
            artist: None,
            author: self.author.clone(),
            description: markdown::description(self.description.as_deref()),
            genre,
            status,
            thumbnail_url: self.image.as_ref().map(|image| image.url.clone()),
            update_strategy: if self.is_complete == Some(true) {
                UpdateStrategy::OnlyFetchOnce
            } else {
                UpdateStrategy::AlwaysUpdate
            },
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    url: String,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
pub(crate) struct LatestEpisodeDto {
    pub toon: Option<ToonDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeDto {
    document_id: String,
    index: i32,
    title: String,
    released_at: Option<String>,
    pages: Vec<PageDto>,
    toon: EpisodeToonDto,
}

impl EpisodeDto {
    #[must_use]
    pub(crate) fn to_s_chapter(&self) -> SChapter {
        let prefix = format!("{} - ", self.toon.title);
        let episode = self.title.strip_prefix(&prefix).unwrap_or(&self.title);
        let name = if self.pages.is_empty() {
            format!("{LOCK} {episode}")
        } else {
            episode.to_owned()
        };
        SChapter {
            url: format!(
                "/r/{}/{}/{}",
                self.toon.document_id, self.document_id, self.index
            ),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: self
                .released_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpisodeToonDto {
    pub document_id: String,
    title: String,
}

#[derive(Deserialize)]
pub(crate) struct EpisodePagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_locked_episodes_without_pages() {
        let episode: EpisodeDto = serde_json::from_str(
            r#"{"documentId":"ep1","index":3,"title":"Culture Shock - Episode 3","pages":[],"toon":{"documentId":"toon1","title":"Culture Shock"}}"#,
        )
        .unwrap();
        let chapter = episode.to_s_chapter();
        assert_eq!(chapter.url, "/r/toon1/ep1/3");
        assert_eq!(chapter.name, "🔒 Episode 3");
    }

    #[test]
    fn keeps_episode_titles_with_pages() {
        let episode: EpisodeDto = serde_json::from_str(
            r#"{"documentId":"ep2","index":4,"title":"Culture Shock - Episode 4","pages":[{"url":"https://x/1.jpg"}],"toon":{"documentId":"toon1","title":"Culture Shock"}}"#,
        )
        .unwrap();
        assert_eq!(episode.to_s_chapter().name, "Episode 4");
    }

    #[test]
    fn reads_the_list_pagination() {
        let list: ListDto<ToonDto> =
            serde_json::from_str(r#"{"data":[],"meta":{"pagination":{"page":2,"pageCount":3}}}"#)
                .unwrap();
        assert!(list.has_next_page());
    }
}
