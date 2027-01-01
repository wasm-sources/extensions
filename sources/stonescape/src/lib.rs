#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ChapterThumbnail, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://stonescape.xyz";
const SOURCE_ID: i64 = 5_914_422_711_950_728_870;

const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];

const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adaptation", "adaptation"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Demons", "demons"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "genderbender"),
    ("Gore", "gore"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Magic", "magic"),
    ("Martial Arts", "martialarts"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Military", "military"),
    ("Monsters", "monsters"),
    ("Mystery", "mystery"),
    ("Post-Apocalyptic", "post-apocalyptic"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("School Life", "schoollife"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujoai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounenai"),
    ("Slice of Life", "sliceoflife"),
    ("Smut", "smut"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
    ("Video Games", "video-games"),
    ("Webtoons", "webtoons"),
    ("Wuxia", "wuxia"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];

pub struct StoneScape {
    info: SourceInfo,
    net: Net,
}

impl StoneScape {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "StoneScape".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("StoneScape ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[derive(Deserialize)]
struct SeriesResponse {
    data: Vec<SeriesDto>,
    #[serde(default)]
    pagination: Option<PaginationDto>,
}

impl SeriesResponse {
    fn into_page(self) -> MangasPage {
        let current = self.pagination.as_ref().map_or(1, |p| p.page.unwrap_or(1));
        let total = self
            .pagination
            .as_ref()
            .map_or(1, |p| p.total_pages.unwrap_or(1));
        MangasPage {
            mangas: self.data.iter().map(SeriesDto::to_smanga).collect(),
            has_next_page: current < total,
        }
    }
}

#[derive(Deserialize)]
struct PaginationDto {
    #[serde(default)]
    page: Option<i32>,
    #[serde(rename = "totalPages", default)]
    total_pages: Option<i32>,
}

#[derive(Deserialize)]
struct SeriesDto {
    title: String,
    slug: String,
    #[serde(rename = "coverUrl", default)]
    cover_url: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "publicationStatus", default)]
    publication_status: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    genres: Option<Vec<String>>,
}

impl SeriesDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/series/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_url
                .as_deref()
                .map(|cover| format!("{BASE_URL}{cover}")),
            ..SManga::default()
        }
    }

    fn to_smanga_details(&self) -> SManga {
        let mut manga = self.to_smanga();
        manga.description.clone_from(&self.description);
        manga.status = match self
            .publication_status
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .as_str()
        {
            "ongoing" => 1,
            "completed" => 2,
            "hiatus" => 6,
            "dropped" => 7,
            "cancelled" => 5,
            _ => 0,
        };
        manga.author.clone_from(&self.author);
        manga.artist.clone_from(&self.artist);
        manga.genre = self.genres.as_ref().map(|genres| {
            genres
                .iter()
                .map(|slug| genre_label(slug))
                .collect::<Vec<_>>()
                .join(", ")
        });
        manga.initialized = true;
        manga
    }
}

#[derive(Deserialize)]
struct ChapterListResponse {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(rename = "chapterId")]
    chapter_id: String,
    #[serde(rename = "chapterNumber")]
    chapter_number: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "createdAt", default)]
    created_at: Option<String>,
    #[serde(rename = "thumbnailUrl", default)]
    thumbnail_url: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, series_slug: &str) -> SChapter {
        let formatted = self
            .chapter_number
            .trim()
            .parse::<f32>()
            .ok()
            .map_or_else(|| self.chapter_number.clone(), |number| format!("{number}"));
        let suffix = self
            .title
            .as_deref()
            .filter(|title| !title.is_empty())
            .map_or_else(String::new, |title| format!(" - {title}"));
        SChapter {
            url: format!("/series/{series_slug}/ch-{formatted}#{}", self.chapter_id),
            name: format!("Chapter {formatted}{suffix}"),
            date_upload: self.created_at.as_deref().map_or(0, parse_instant),
            number: formatted
                .parse()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            chapter_number: formatted.parse::<f32>().unwrap_or(-1.0),
            thumbnail: self.thumbnail_url.as_deref().and_then(|path| {
                ChapterThumbnail::clamped(format!("{BASE_URL}{path}"), 202.0 / 120.0)
            }),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDetailsDto {
    #[serde(default)]
    pages: Vec<PageDto>,
    #[serde(default)]
    images: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    #[serde(rename = "pageNumber", default)]
    page_number: i32,
    url: String,
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |datetime| datetime.timestamp_millis())
}

fn genre_label(slug: &str) -> String {
    GENRES
        .iter()
        .find(|(_, value)| value.eq_ignore_ascii_case(slug))
        .map_or_else(
            || {
                let mut chars = slug.chars();
                chars.next().map_or_else(String::new, |first| {
                    first.to_uppercase().collect::<String>() + chars.as_str()
                })
            },
            |(name, _)| (*name).to_owned(),
        )
}

fn normalize(value: &str) -> String {
    value.replace(['-', ' '], "")
}

fn find_genre(query: &str) -> Option<&'static str> {
    let normalized = normalize(query);
    GENRES
        .iter()
        .find(|(name, slug)| {
            name.eq_ignore_ascii_case(query)
                || slug.eq_ignore_ascii_case(query)
                || normalize(name).eq_ignore_ascii_case(&normalized)
        })
        .map(|(_, slug)| *slug)
}

fn filter_value(entries: &'static [(&'static str, &'static str)], state: i32) -> &'static str {
    entries
        .get(usize::try_from(state).unwrap_or(usize::MAX))
        .map_or("", |(_, value)| *value)
}

fn search_url(
    page: i32,
    query: &str,
    status_state: i32,
    selected_genres: &[bool],
) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/api/series"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("page", &page.to_string());
        pairs.append_pair("limit", "24");
        pairs.append_pair("contentType", "manhwa");
        if status_state != 0 {
            pairs.append_pair("status", filter_value(STATUSES, status_state));
        }
        let mut genres: Vec<&str> = GENRES
            .iter()
            .enumerate()
            .filter(|(index, _)| selected_genres.get(*index).copied().unwrap_or(false))
            .map(|(_, (_, slug))| *slug)
            .collect();
        if !query.is_empty() {
            match find_genre(query) {
                Some(slug) => {
                    if !genres.contains(&slug) {
                        genres.push(slug);
                    }
                }
                None => {
                    pairs.append_pair("search", query);
                }
            }
        }
        if !genres.is_empty() {
            pairs.append_pair("genres", &genres.join(","));
        }
    }
    Ok(url)
}

#[async_trait]
impl Source for StoneScape {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/api/series/popular?page={page}&period=week&contentType=manhwa&limit=24"
        );
        let response: SeriesResponse = self.get_json(url).await?;
        Ok(response.into_page())
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/api/series?page={page}&limit=24&contentType=manhwa");
        let response: SeriesResponse = self.get_json(url).await?;
        Ok(response.into_page())
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut status = 0;
        let mut genres = vec![false; GENRES.len()];
        for change in filters {
            match change.position {
                0 => {
                    if let Some(state) = change.select_state {
                        status = state;
                    }
                }
                1 => {
                    if let Some(group) = change.group_change.as_deref()
                        && let Ok(index) = usize::try_from(group.position)
                        && let Some(slot) = genres.get_mut(index)
                        && let Some(selected) = group.check_box_state
                    {
                        *slot = selected;
                    }
                }
                _ => {}
            }
        }
        let url = search_url(page, query, status, &genres)?;
        let response: SeriesResponse = self.get_json(url.to_string()).await?;
        Ok(response.into_page())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.rsplit('/').next().unwrap_or("");
        let updated = if details {
            let series: SeriesDto = self
                .get_json(format!("{BASE_URL}/api/series/by-slug/{slug}"))
                .await?;
            series.to_smanga_details()
        } else {
            manga.clone()
        };
        let list = if chapters_requested {
            let response: ChapterListResponse = self
                .get_json(format!("{BASE_URL}/api/series/by-slug/{slug}/chapters"))
                .await?;
            response
                .chapters
                .iter()
                .map(|chapter| chapter.to_schapter(slug))
                .rev()
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let path = chapter
                    .url
                    .split_once('#')
                    .map_or(chapter.url.as_str(), |(path, _)| path);
                Some(format!("{BASE_URL}{path}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter.url.split_once('#').map_or("", |(_, id)| id);
        let response: ChapterDetailsDto = self
            .get_json(format!("{BASE_URL}/api/chapters/{chapter_id}/pages"))
            .await?;
        let pages = if response.pages.is_empty() {
            response.images
        } else {
            response.pages
        };
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: if page.page_number > 0 {
                    page.page_number - 1
                } else {
                    i32::try_from(index).unwrap_or(i32::MAX)
                },
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{}", page.url)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_latest_url() {
        assert_eq!(
            format!("{BASE_URL}/api/series?page=2&limit=24&contentType=manhwa"),
            "https://stonescape.xyz/api/series?page=2&limit=24&contentType=manhwa"
        );
        assert_eq!(filter_value(STATUSES, 1), "ongoing");
        assert_eq!(filter_value(STATUSES, 0), "");
    }

    #[test]
    fn builds_search_urls() {
        let url = search_url(1, "love", 0, &vec![false; GENRES.len()]).unwrap();
        assert_eq!(
            url.as_str(),
            "https://stonescape.xyz/api/series?page=1&limit=24&contentType=manhwa&search=love"
        );
        let url = search_url(1, "", 3, &vec![false; GENRES.len()]).unwrap();
        assert_eq!(
            url.as_str(),
            "https://stonescape.xyz/api/series?page=1&limit=24&contentType=manhwa&status=hiatus"
        );
    }

    #[test]
    fn turns_genre_queries_into_filters() {
        assert_eq!(find_genre("Action"), Some("action"));
        assert_eq!(find_genre("sci fi"), Some("sci-fi"));
        assert_eq!(find_genre("nothing"), None);
        let mut selected = vec![false; GENRES.len()];
        *selected.first_mut().unwrap() = true;
        let url = search_url(1, "Action", 0, &selected).unwrap();
        assert_eq!(
            url.as_str(),
            "https://stonescape.xyz/api/series?page=1&limit=24&contentType=manhwa&genres=action"
        );
    }

    #[test]
    fn labels_genres() {
        assert_eq!(genre_label("webtoons"), "Webtoons");
        assert_eq!(genre_label("unknown"), "Unknown");
    }

    #[test]
    fn formats_chapters() {
        let chapter = ChapterDto {
            chapter_id: "id".to_owned(),
            chapter_number: "79.50".to_owned(),
            title: None,
            created_at: Some("2026-02-26T16:21:10.229Z".to_owned()),
            thumbnail_url: None,
        };
        let converted = chapter.to_schapter("plaything");
        assert_eq!(converted.name, "Chapter 79.5");
        assert_eq!(converted.url, "/series/plaything/ch-79.5#id");
        assert_eq!(converted.chapter_number.to_bits(), 79.5f32.to_bits());
    }
}
