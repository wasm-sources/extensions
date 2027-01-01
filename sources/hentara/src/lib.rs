mod date;
mod dto;

use std::cmp::{Ordering, Reverse};
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::date::parse_instant;
use crate::dto::{
    HentaraComicDto, HentaraEpisodeDto, HentaraEpisodeShortDto, HentaraIndexDto, HentaraMangaDto,
};

#[cfg(target_arch = "wasm32")]
mod wasm;

pub const BASE_URL: &str = "https://hentara.com";
const API_BASE: &str = "https://hentara.com/r2-data";
const SOURCE_ID: i64 = 7_009_504_251_263_254_629;
const SOURCE_NAME: &str = "Hentara";

const SORTS: &[&str] = &["Latest", "Popular", "Alphabetical"];
const GENRES: &[&str] = &[
    "Any",
    "Action",
    "BL",
    "Cheating",
    "Detective",
    "Drama",
    "Harem",
    "In-Law",
    "MILF",
    "Married",
    "Office",
    "Romance",
    "Spin-Off",
    "Thriller",
    "University",
    "College",
    "Nerd",
];

struct Api;

impl Api {
    fn index() -> String {
        format!("{API_BASE}/index.json")
    }

    fn comic(slug: &str) -> String {
        format!("{API_BASE}/comics/{slug}.json")
    }

    fn episode(slug: &str, episode: i32) -> String {
        format!("{API_BASE}/episodes/{slug}/{episode}.json")
    }
}

pub struct Hentara {
    info: SourceInfo,
    net: Net,
}

impl Hentara {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_index(
        &self,
        query: &str,
        sort_idx: usize,
        genre_idx: usize,
    ) -> Result<MangasPage, SourceError> {
        let data: HentaraIndexDto = self.get_json(Api::index()).await?;
        Ok(MangasPage {
            mangas: select_mangas(&data.comics, query, sort_idx, genre_idx),
            has_next_page: false,
        })
    }
}

fn select_mangas(
    comics: &[HentaraComicDto],
    query: &str,
    sort_idx: usize,
    genre_idx: usize,
) -> Vec<SManga> {
    let genre = GENRES.get(genre_idx).copied().unwrap_or("Any");
    let genre_key = genre.to_lowercase();
    let needle = query.trim().to_lowercase();

    let mut selected: Vec<&HentaraComicDto> = comics
        .iter()
        .filter(|comic| needle.is_empty() || comic.title.to_lowercase().contains(&needle))
        .filter(|comic| {
            genre_key == "any"
                || comic
                    .genres
                    .iter()
                    .any(|genre| genre.name.to_lowercase() == genre_key)
        })
        .collect();

    match sort_idx {
        0 => selected
            .sort_by_key(|comic| Reverse(parse_instant(comic.latest_episode_date.as_deref()))),
        1 => selected.sort_by_key(|comic| Reverse(comic.view_count)),
        2 => selected.sort_by(|a, b| utf16_order(&a.title, &b.title)),
        _ => {}
    }

    selected
        .into_iter()
        .map(HentaraComicDto::to_smanga)
        .collect()
}

fn utf16_order(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<i32> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

fn chapter_number(episode: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let number = episode as f32;
    number
}

fn episode_chapter(comic_slug: &str, episode: &HentaraEpisodeShortDto) -> SChapter {
    SChapter {
        url: format!("/manhwa/{comic_slug}/chapter-{}", episode.episode_number),
        name: episode.chapter_name(),
        chapter_number: chapter_number(episode.episode_number),
        scanlator: None,
        date_upload: parse_instant(episode.created_at.as_deref()),
        memo: Map::new(),
        ..Default::default()
    }
}

#[async_trait]
impl Source for Hentara {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|sort| (*sort).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRES.iter().map(|genre| (*genre).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: ext_common::api::PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.search_index("", 1, 0).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.search_index("", 0, 0).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort_idx = select_state(filters, 0).unwrap_or(0);
        let genre_idx = select_state(filters, 1).unwrap_or(0);
        self.search_index(
            query,
            usize::try_from(sort_idx).unwrap_or(0),
            usize::try_from(genre_idx).unwrap_or(0),
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .rsplit_once('/')
            .map_or(manga.url.as_str(), |(_, slug)| slug);
        let data: HentaraMangaDto = self.get_json(Api::comic(slug)).await?;
        let mut chapters: Vec<SChapter> = data
            .episodes
            .iter()
            .map(|episode| episode_chapter(&data.comic.slug, episode))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        let mut updated = data.comic.to_smanga();
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let segments: Vec<&str> = chapter.url.trim_matches('/').split('/').collect();
        let malformed = || SourceError::Other(format!("Malformed chapter URL: {}", chapter.url));
        let [_, slug, encoded, ..] = segments.as_slice() else {
            return Err(malformed());
        };
        let episode = encoded
            .split_once("chapter-")
            .map_or(*encoded, |(_, number)| number)
            .parse::<i32>()
            .map_err(|_error| malformed())?;
        let data: HentaraEpisodeDto = self.get_json(Api::episode(slug, episode)).await?;
        Ok(data
            .pages
            .iter()
            .map(|page| Page {
                index: page.page_number - 1,
                url: String::new(),
                image_url: Some(page.image_url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::HentaraGenreDto;

    fn comic(
        title: &str,
        view_count: i32,
        latest_episode_date: Option<&str>,
        genres: &[&str],
    ) -> HentaraComicDto {
        HentaraComicDto {
            title: title.to_owned(),
            slug: title.to_lowercase().replace(' ', "-"),
            thumbnail_url: None,
            view_count,
            latest_episode_date: latest_episode_date.map(str::to_owned),
            genres: genres
                .iter()
                .map(|name| HentaraGenreDto {
                    name: (*name).to_owned(),
                })
                .collect(),
        }
    }

    fn titles(mangas: &[SManga]) -> Vec<&str> {
        mangas
            .iter()
            .map(|manga| manga.title.as_deref().unwrap_or_default())
            .collect()
    }

    #[test]
    fn latest_sort_is_newest_first_with_missing_dates_last() {
        let comics = vec![
            comic("No Date", 0, None, &[]),
            comic("Old", 0, Some("2025-01-01T00:00:00Z"), &[]),
            comic("New", 0, Some("2026-01-01T00:00:00Z"), &[]),
        ];
        let selected = select_mangas(&comics, "", 0, 0);
        assert_eq!(titles(&selected), ["New", "Old", "No Date"]);
    }

    #[test]
    fn popular_sort_is_by_view_count_and_stable() {
        let comics = vec![
            comic("A", 0, None, &[]),
            comic("B", 5, None, &[]),
            comic("C", 0, None, &[]),
            comic("D", 5, None, &[]),
        ];
        let selected = select_mangas(&comics, "", 1, 0);
        assert_eq!(titles(&selected), ["B", "D", "A", "C"]);
    }

    #[test]
    fn alphabetical_sort_uses_code_unit_order() {
        let comics = vec![
            comic("beta", 0, None, &[]),
            comic("Alpha", 0, None, &[]),
            comic("gamma", 0, None, &[]),
        ];
        let selected = select_mangas(&comics, "", 2, 0);
        assert_eq!(titles(&selected), ["Alpha", "beta", "gamma"]);
    }

    #[test]
    fn query_matches_titles_case_insensitively() {
        let comics = vec![
            comic("Love Story", 0, None, &[]),
            comic("Other", 0, None, &[]),
        ];
        assert_eq!(
            titles(&select_mangas(&comics, "LOVE", 3, 0)),
            ["Love Story"]
        );
        assert_eq!(titles(&select_mangas(&comics, "   ", 3, 0)).len(), 2);
    }

    #[test]
    fn genre_matches_case_insensitively() {
        let comics = vec![
            comic("One", 0, None, &["Romance", "Drama"]),
            comic("Two", 0, None, &["Action"]),
        ];
        let genre_idx = GENRES.iter().position(|g| *g == "Romance").unwrap();
        assert_eq!(titles(&select_mangas(&comics, "", 3, genre_idx)), ["One"]);
        assert_eq!(titles(&select_mangas(&comics, "", 3, 0)).len(), 2);
    }

    #[test]
    fn genre_lookup_is_case_insensitive() {
        let comics = vec![comic("One", 0, None, &["romance"])];
        let genre_idx = GENRES.iter().position(|g| *g == "Romance").unwrap();
        assert_eq!(titles(&select_mangas(&comics, "", 3, genre_idx)), ["One"]);
    }

    #[test]
    fn unknown_genre_index_is_any() {
        let comics = vec![
            comic("One", 0, None, &["Romance"]),
            comic("Two", 0, None, &["Action"]),
        ];
        assert_eq!(titles(&select_mangas(&comics, "", 3, 99)).len(), 2);
    }
}
