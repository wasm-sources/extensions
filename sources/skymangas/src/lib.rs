mod dto;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ApiResponse, ChapterItem, ChapterPages, MangaDetails, MangaItem, PagedResponse};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://skymangas.com";
const API_ROOT: &str = "https://api.skymangas.com";
const MEMO_ID: &str = "id";
const PAGE_SIZE: i32 = 24;
const CHAPTER_PAGE_SIZE: i32 = 100;
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";

const SORTS: &[(&str, &str)] = &[
    ("Populares", "popular"),
    ("Recientes", "latest"),
    ("Actualizados", "updated"),
    ("Mejor valorados", "rating"),
    ("Más seguidos", "follows"),
    ("Más capítulos", "chapters"),
    ("A-Z", "alpha"),
];
const UPDATED_SORT: usize = 2;

const AVAILABILITY: &[(&str, &str)] = &[
    ("Con capítulos", "readable"),
    ("Todos", "all"),
    ("Sin capítulos", "catalog_only"),
];

const DEMOGRAPHICS: &[(i32, &str)] = &[
    (1, "Shounen"),
    (2, "Shoujo"),
    (3, "Seinen"),
    (4, "Josei"),
    (5, "Kodomo"),
];

#[derive(Default)]
struct Query {
    sort: usize,
    availability: usize,
    year_from: Option<i32>,
    year_to: Option<i32>,
    chapter_count_min: Option<i32>,
}

pub struct SkyMangas {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl SkyMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_603_660_728_091_602_676,
                name: "SkyMangas".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("SkyMangas ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn api_url(segments: &[&str]) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(API_ROOT).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .extend(["api", "v1"])
            .extend(segments);
        Ok(url)
    }

    fn search_url(query: &str, state: &Query) -> Result<Url, SourceError> {
        let mut url = Self::api_url(&["manhuas", "search"])?;
        {
            let mut pairs = url.query_pairs_mut();
            if !query.trim().is_empty() {
                pairs.append_pair("q", query.trim());
            }
            pairs.append_pair(
                "sort",
                SORTS
                    .get(state.sort)
                    .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
                    .1,
            );
            pairs.append_pair(
                "availability",
                AVAILABILITY
                    .get(state.availability)
                    .ok_or_else(|| SourceError::Other("invalid AVAILABILITY index".to_owned()))?
                    .1,
            );
            for (param, value) in [
                ("yearFrom", state.year_from),
                ("yearTo", state.year_to),
                ("chapterCountMin", state.chapter_count_min),
            ] {
                if let Some(value) = value {
                    pairs.append_pair(param, &value.to_string());
                }
            }
        }
        Ok(url)
    }

    async fn fetch_manga_list(&self, mut url: Url, page: i32) -> Result<MangasPage, SourceError> {
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("perPage", &PAGE_SIZE.to_string());
        let response = self.net.send(Self::xhr(url.as_str())).await?.success()?;
        let parsed: PagedResponse<MangaItem> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: parsed.data.iter().map(to_smanga).collect(),
            has_next_page: parsed.meta.page < parsed.meta.total_pages,
        })
    }

    fn xhr(url: &str) -> Request {
        Request::get(url)
            .header("Accept", "application/json")
            .header("X-Requested-With", "XMLHttpRequest")
    }

    async fn fetch_details(&self, slug: &str) -> Result<MangaDetails, SourceError> {
        let url = Self::api_url(&["manhuas", slug])?;
        let response = self.net.send(Self::xhr(url.as_str())).await?.success()?;
        let parsed: ApiResponse<MangaDetails> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.data)
    }

    async fn fetch_chapters(&self, id: &str, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let first = self.fetch_chapter_page(id, 1).await?;
        let total = first.meta.total_pages;
        let mut items = first.data;
        for page in 2..=total {
            items.extend(self.fetch_chapter_page(id, page).await?.data);
        }
        Ok(items
            .iter()
            .map(|chapter| to_schapter(chapter, slug))
            .collect())
    }

    async fn fetch_chapter_page(
        &self,
        id: &str,
        page: i32,
    ) -> Result<PagedResponse<ChapterItem>, SourceError> {
        let mut url = Self::api_url(&["chapters", "manhua", id])?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("perPage", &CHAPTER_PAGE_SIZE.to_string())
            .append_pair("sort", "desc");
        let response = self.net.send(Self::xhr(url.as_str())).await?.success()?;
        serde_json::from_slice(&response.body)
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

fn image_url(path: &str) -> Option<String> {
    Url::parse(API_ROOT)
        .ok()?
        .join(path)
        .ok()
        .map(|url| url.to_string())
}

fn status_of(status_id: i32) -> i32 {
    match status_id {
        1 => 1,
        2 => 2,
        3 => 6,
        4 => 5,
        _ => 0,
    }
}

fn memo_id(id: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert(MEMO_ID.to_owned(), Value::from(id.to_owned()));
    memo
}

fn to_smanga(item: &MangaItem) -> SManga {
    SManga {
        url: item.slug.clone(),
        title: Some(item.title.clone()),
        thumbnail_url: item.cover_url.as_deref().and_then(image_url),
        status: item.status_id.map_or(0, status_of),
        memo: memo_id(&item.id),
        ..SManga::default()
    }
}

fn details_genre(details: &MangaDetails) -> Option<String> {
    let demographic = details.demographic_id.and_then(|id| {
        DEMOGRAPHICS
            .iter()
            .find(|(value, _)| *value == id)
            .map(|(_, name)| (*name).to_owned())
    });
    let mut names: Vec<String> = details.origination_name.clone().into_iter().collect();
    names.extend(demographic);
    names.extend(details.genres.iter().map(|tag| tag.name.clone()));
    names.extend(details.tags.iter().map(|tag| tag.name.clone()));
    let mut seen = Vec::new();
    let names: Vec<String> = names
        .into_iter()
        .filter(|name| {
            if seen.contains(name) {
                false
            } else {
                seen.push(name.clone());
                true
            }
        })
        .collect();
    let joined = names.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn details_description(details: &MangaDetails) -> Option<String> {
    let mut out = String::new();
    let mut info = Vec::new();
    if details.rating_count > 0 {
        info.push(format!(
            "★ {:.1} ({})",
            details.rating_avg, details.rating_count
        ));
    }
    if let Some(year) = details.year_release {
        info.push(year.to_string());
    }
    if !info.is_empty() {
        out.push_str(&info.join(" · "));
        out.push_str("\n\n");
    }
    if let Some(synopsis) = details
        .synopsis
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(synopsis);
        out.push_str("\n\n");
    }
    let mut alt_titles: Vec<String> = details.title_original.clone().into_iter().collect();
    alt_titles.extend(
        details
            .title_alt
            .as_deref()
            .unwrap_or_default()
            .split('\n')
            .map(str::to_owned),
    );
    let mut seen = Vec::new();
    let alt_titles: Vec<String> = alt_titles
        .into_iter()
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty() && *title != details.title)
        .filter(|title| {
            if seen.contains(title) {
                false
            } else {
                seen.push(title.clone());
                true
            }
        })
        .collect();
    if !alt_titles.is_empty() {
        out.push_str("**Títulos alternativos:**\n");
        for title in alt_titles {
            out.push_str("- ");
            out.push_str(&title);
            out.push('\n');
        }
    }
    let out = out.trim().to_owned();
    if out.is_empty() { None } else { Some(out) }
}

fn details_to_smanga(details: &MangaDetails) -> SManga {
    SManga {
        url: details.slug.clone(),
        title: Some(details.title.clone()),
        author: details
            .author
            .as_deref()
            .map(str::trim)
            .filter(|author| !author.is_empty())
            .map(str::to_owned),
        artist: details
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|artist| !artist.is_empty())
            .map(str::to_owned),
        thumbnail_url: details.cover_url.as_deref().and_then(image_url),
        status: status_of(details.status_id),
        genres: details_genre(details)
            .as_deref()
            .unwrap_or_default()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        original_language: details
            .origination_name
            .as_deref()
            .and_then(|s| {
                ext_common::metadata::comic_type_language(s)
                    .or_else(|| ext_common::metadata::country_language(s))
            })
            .map(str::to_owned),
        rating: (details.rating_count > 0)
            .then_some(details.rating_avg)
            .and_then(|score| {
                ext_common::metadata::rating_from_scale(score, 5.0, Some(details.rating_count))
            }),
        alt_titles: details
            .title_original
            .iter()
            .cloned()
            .chain(
                details
                    .title_alt
                    .iter()
                    .flat_map(|s| s.split('\n'))
                    .map(str::to_owned),
            )
            .collect(),
        extra_info: [("Año", details.year_release.map(|v| v.to_string()))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value,
                    })
            })
            .collect(),
        genre: details_genre(details),
        description: details_description(details),
        memo: memo_id(&details.id),
        ..SManga::default()
    }
}

fn chapter_number_string(value: f64) -> String {
    let formatted = format!("{value:?}");
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

fn to_schapter(item: &ChapterItem, slug: &str) -> SChapter {
    let number = chapter_number_string(item.chapter_number);
    let mut name = format!("Capítulo {number}");
    if let Some(title) = item
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        name.push_str(": ");
        name.push_str(title);
    }
    SChapter {
        url: format!("{slug}/{number}"),
        name,
        number: Some(ext_common::metadata::chapter_number_string(
            item.chapter_number,
        )),
        scanlators: item
            .group_names
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        chapter_number: item.chapter_number.to_string().parse().unwrap_or_default(),
        scanlator: item
            .group_names
            .as_deref()
            .map(str::trim)
            .filter(|group| !group.is_empty())
            .map(str::to_owned),
        date_upload: item
            .published_at
            .as_deref()
            .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
            .map_or(0, |date| date.timestamp_millis()),
        ..SChapter::default()
    }
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/manhua/{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}/leer/{}", chapter.url)
}

fn select_state(changes: &[FilterChange], position: i32, options: usize) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < options)
        .unwrap_or(0)
}

fn text_number(changes: &[FilterChange], position: i32) -> Option<i32> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.as_deref())
        .and_then(|text| text.trim().parse::<i32>().ok())
}

#[async_trait]
impl Source for SkyMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Disponibilidad".to_owned(),
                values: AVAILABILITY
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Año desde".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Año hasta".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Mínimo de capítulos".to_owned(),
                default: String::new(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::search_url("", &Query::default())?;
        self.fetch_manga_list(url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let query = Query {
            sort: UPDATED_SORT,
            ..Query::default()
        };
        let url = Self::search_url("", &query)?;
        self.fetch_manga_list(url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = Query {
            sort: select_state(filters, 0, SORTS.len()),
            availability: select_state(filters, 1, AVAILABILITY.len()),
            year_from: text_number(filters, 2),
            year_to: text_number(filters, 3),
            chapter_count_min: text_number(filters, 4),
        };
        let url = Self::search_url(query, &state)?;
        self.fetch_manga_list(url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let stored_id = manga
            .memo
            .get(MEMO_ID)
            .and_then(Value::as_str)
            .map(str::to_owned);
        let details = if fetch_details || stored_id.is_none() {
            Some(self.fetch_details(&manga.url).await?)
        } else {
            None
        };
        let chapter_list = if fetch_chapters {
            let id = match (&stored_id, &details) {
                (Some(id), _) => id.clone(),
                (None, Some(details)) => details.id.clone(),
                (None, None) => {
                    return Err(SourceError::Other("Missing manga id".to_owned()));
                }
            };
            self.fetch_chapters(&id, &manga.url).await?
        } else {
            chapters
        };
        let mut updated = details.as_ref().map_or(manga, details_to_smanga);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, number) = chapter
            .url
            .split_once('/')
            .ok_or_else(|| SourceError::Other("Invalid chapter url".to_owned()))?;
        let url = Self::api_url(&["chapters", slug, number])?;
        let response = self.net.send(Self::xhr(url.as_str())).await?.success()?;
        let parsed: ApiResponse<ChapterPages> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed
            .data
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: image_url(&page.image_url),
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn builds_search_urls_in_the_recorded_order() {
        let url = SkyMangas::search_url("love", &Query::default())
            .ok()
            .map(|url| url.to_string());
        assert_eq!(
            url,
            Some(
                "https://api.skymangas.com/api/v1/manhuas/search?q=love&sort=popular&availability=readable"
                    .to_owned()
            )
        );
        let latest = SkyMangas::search_url(
            "",
            &Query {
                sort: UPDATED_SORT,
                ..Query::default()
            },
        )
        .ok()
        .map(|url| url.to_string());
        assert_eq!(
            latest,
            Some(
                "https://api.skymangas.com/api/v1/manhuas/search?sort=updated&availability=readable"
                    .to_owned()
            )
        );
    }

    #[test]
    fn formats_chapter_numbers_and_statuses() {
        assert_eq!(chapter_number_string(188.0), "188");
        assert_eq!(chapter_number_string(12.5), "12.5");
        assert_eq!(status_of(1), 1);
        assert_eq!(status_of(3), 6);
        assert_eq!(status_of(4), 5);
    }

    #[test]
    fn builds_details_descriptions_and_genres() {
        let details = MangaDetails {
            id: "63".to_owned(),
            title: "Title".to_owned(),
            slug: "slug".to_owned(),
            title_alt: Some("Alt A\nAlt B".to_owned()),
            title_original: Some("Original".to_owned()),
            synopsis: Some("  Plot.  ".to_owned()),
            cover_url: None,
            author: None,
            artist: None,
            status_id: 1,
            origination_name: Some("Manhwa".to_owned()),
            demographic_id: Some(3),
            genres: vec![crate::dto::Tag {
                name: "Action".to_owned(),
            }],
            tags: Vec::new(),
            rating_avg: 5.0,
            rating_count: 12,
            year_release: Some(2024),
        };
        assert_eq!(
            details_description(&details).as_deref(),
            Some(
                "★ 5.0 (12) · 2024\n\nPlot.\n\n**Títulos alternativos:**\n- Original\n- Alt A\n- Alt B"
            )
        );
        assert_eq!(
            details_genre(&details).as_deref(),
            Some("Manhwa, Seinen, Action")
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
