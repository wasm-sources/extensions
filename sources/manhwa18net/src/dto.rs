use ext_common::api::{SManga, UpdateStrategy};
use scraper::Html;
use serde::Deserialize;

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_UNKNOWN: i32 = 0;

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub props: PropsDto,
}

#[derive(Deserialize)]
pub(crate) struct PropsDto {
    #[serde(default)]
    pub paginate: Option<PaginateDto>,
    #[serde(default, rename = "popularManga")]
    pub popular_manga: Option<PaginateDto>,
    #[serde(default)]
    pub mangas: Option<PaginateDto>,
    #[serde(default, rename = "latestManhwaMain")]
    pub latest_manhwa_main: Option<PaginateDto>,
    #[serde(default)]
    pub manga: Option<MangaDto>,
    #[serde(default)]
    pub chapters: Option<Vec<ChapterDto>>,
    #[serde(default, rename = "chapterContent")]
    pub chapter_content: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PaginateDto {
    pub data: Vec<MangaDto>,
    #[serde(default)]
    pub next_page_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub thumb_url: Option<String>,
    #[serde(default)]
    pub pilot: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<GenreDto>>,
    #[serde(default)]
    pub artists: Option<Vec<ArtistDto>>,
    #[serde(default)]
    pub status_id: Option<i32>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ArtistDto {
    pub name: String,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let artist = self.artists.as_ref().map(|artists| {
            artists
                .iter()
                .map(|artist| artist.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let artist = artist.filter(|names| !names.trim().is_empty());
        let thumbnail_url = fix_image_url(
            base_url,
            self.cover_url.as_deref().or(self.thumb_url.as_deref()),
        );
        SManga {
            title: Some(self.name.clone()),
            description: self
                .pilot
                .as_deref()
                .or(self.description.as_deref())
                .map(html_text),
            thumbnail_url,
            genre: self.genres.as_ref().map(|genres| {
                genres
                    .iter()
                    .map(|genre| genre.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            author: artist.clone(),
            artist,
            status: match self.status_id {
                Some(0) => STATUS_ONGOING,
                Some(1 | 2) => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_list_smanga(&self, base_url: &str) -> SManga {
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.name.clone()),
            thumbnail_url: fix_image_url(
                base_url,
                self.cover_url.as_deref().or(self.thumb_url.as_deref()),
            ),
            ..SManga::default()
        }
    }
}

#[must_use]
pub(crate) fn fix_image_url(base_url: &str, url: Option<&str>) -> Option<String> {
    let url = url.map(str::trim).filter(|url| !url.is_empty())?;
    if url.starts_with("http") {
        Some(url.to_owned())
    } else if url.starts_with('/') {
        Some(format!("{base_url}{url}"))
    } else {
        Some(format!("{base_url}/{url}"))
    }
}

#[must_use]
pub(crate) fn html_text(html: &str) -> String {
    let raw: String = Html::parse_document(html).root_element().text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_urls_are_made_absolute() {
        assert_eq!(
            fix_image_url("https://manhwa18.net", Some("https://cdn.test/a.jpg")),
            Some("https://cdn.test/a.jpg".to_owned())
        );
        assert_eq!(
            fix_image_url("https://manhwa18.net", Some("/storage/a.jpg")),
            Some("https://manhwa18.net/storage/a.jpg".to_owned())
        );
        assert_eq!(
            fix_image_url("https://manhwa18.net", Some("storage/a.jpg")),
            Some("https://manhwa18.net/storage/a.jpg".to_owned())
        );
        assert_eq!(fix_image_url("https://manhwa18.net", Some("  ")), None);
    }

    #[test]
    fn html_text_strips_tags_and_normalizes_whitespace() {
        assert_eq!(
            html_text("<p>Hello   <b>world</b></p>\n<p>again</p>"),
            "Hello world again"
        );
    }
}
