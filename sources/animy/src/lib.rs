#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::America::Sao_Paulo;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://animy.net";
const SOURCE_ID: i64 = 4_704_251_131_541_894_836;
const PAGE_SIZE: i32 = 24;
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

const TYPES: [(&str, &str); 5] = [
    ("Todos", ""),
    ("Mangá", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Webtoon", "webtoon"),
];

const STATUSES: [(&str, &str); 5] = [
    ("Todos", ""),
    ("Em andamento", "ongoing"),
    ("Completo", "completed"),
    ("Em hiato", "hiatus"),
    ("Cancelado", "cancelled"),
];

#[derive(Deserialize)]
struct MangaListResponse {
    items: Vec<MangaItem>,
    total: i64,
}

#[derive(Deserialize)]
struct GenresDto {
    #[serde(default)]
    genres: Vec<String>,
}

#[derive(Deserialize)]
struct MangaRef {
    id: i64,
    t: String,
}

impl MangaRef {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.t.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct MangaItem {
    id: i64,
    t: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    desc: Option<String>,
    #[serde(default)]
    g: Vec<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    au: Option<String>,
    #[serde(default)]
    r#type: Option<String>,
}

impl MangaItem {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.t.clone()),
            thumbnail_url: self.cover.clone(),
            description: self.desc.clone(),
            author: self.au.clone(),
            genre: Some(genre(self.r#type.as_deref(), &self.g)),
            status: parse_status(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct MangaDetails {
    id: i64,
    t: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    desc: Option<String>,
    #[serde(default)]
    g: Vec<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    au: Option<String>,
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

impl MangaDetails {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.t.clone()),
            thumbnail_url: self.cover.clone(),
            description: self.desc.clone(),
            author: self.au.clone(),
            genre: Some(genre(self.r#type.as_deref(), &self.g)),
            status: parse_status(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDto {
    number: f64,
    #[serde(default)]
    date: Option<String>,
}

impl ChapterDto {
    fn to_chapter(&self, manga_id: i64) -> SChapter {
        let number = number_text(self.number);
        SChapter {
            url: format!("{manga_id}/{number}"),
            name: format!("Capítulo {number}"),
            chapter_number: chapter_number(self.number),
            date_upload: self.date.as_deref().map_or(0, parse_date),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDetails {
    #[serde(default)]
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    number: i32,
    #[serde(rename = "imageUrl")]
    image_url: String,
}

pub struct Animy {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
}

impl Animy {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Animy".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Animy ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_genres(&self, genres: Vec<String>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn load_genres(&self) -> Result<Vec<String>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/v1/mangas/meta/genres"
            )))
            .await?
            .success()?;
        let dto: GenresDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut genres = dto.genres;
        genres.sort();
        self.store_genres(genres.clone());
        Ok(genres)
    }

    async fn api(&self, path: &str) -> Result<Vec<u8>, SourceError> {
        Ok(self
            .net
            .send(Request::get(format!("{BASE_URL}/api/v1/{path}")))
            .await?
            .success()?
            .body)
    }

    async fn list(&self, page: i32, pairs: &[(&str, String)]) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_SIZE;
        let mut url = Url::parse(&format!("{BASE_URL}/api/v1/mangas"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("offset", &offset.to_string());
            query.append_pair("limit", &PAGE_SIZE.to_string());
            for (key, value) in pairs {
                query.append_pair(key, value);
            }
        }
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let list: MangaListResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page =
            i64::from(offset) + i64::try_from(list.items.len()).unwrap_or(0) < list.total;
        Ok(MangasPage {
            mangas: list.items.iter().map(MangaItem::to_smanga).collect(),
            has_next_page,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        let slug = manga
            .title
            .as_deref()
            .unwrap_or_default()
            .nfd()
            .filter(|character| !is_combining_mark(*character))
            .collect::<String>()
            .to_lowercase();
        let slug = slug
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        format!("{BASE_URL}/manga/{slug}/")
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        if segments.first() != Some(&"manga") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let body = self.api(&format!("mangas/slug/{slug}")).await?;
        let manga: MangaRef =
            serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(Some(manga.to_smanga()))
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let body = self.api(&format!("mangas/{}", manga.url)).await?;
        let details: MangaDetails =
            serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut chapters: Vec<SChapter> = details
            .chapters
            .iter()
            .map(|chapter| chapter.to_chapter(details.id))
            .collect();
        chapters.reverse();
        Ok(MangaUpdate {
            manga: details.to_smanga(),
            chapters,
            related: None,
        })
    }
}

fn genre(kind: Option<&str>, genres: &[String]) -> String {
    let mut values = genres.to_vec();
    if let Some(kind) = kind.filter(|kind| *kind != "manga") {
        values.push(kind.to_owned());
    }
    values.join(", ")
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        _ => 0,
    }
}

fn number_text(number: f64) -> String {
    let text = format!("{number}");
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32"
)]
fn chapter_number(number: f64) -> f32 {
    number as f32
}

fn parse_date(date: &str) -> i64 {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|date| {
            date.and_hms_opt(0, 0, 0)
                .and_then(|date| Sao_Paulo.from_local_datetime(&date).earliest())
        })
        .map_or(0, |date| date.timestamp_millis())
}

fn selected(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn build_filters(genres: Option<&[String]>) -> Vec<Filter> {
    let genre_values = std::iter::once("Todos".to_owned()).chain(genres.map_or_default(|genres| {
        let mut sorted = genres.to_vec();
        sorted.sort();
        sorted
    }));
    vec![
        Filter::Select {
            name: "Tipo".to_owned(),
            values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Gênero".to_owned(),
            values: genre_values.collect(),
            default: 0,
        },
    ]
}

#[async_trait]
impl Source for Animy {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_genres();
        let mut filters = build_filters(cached.as_deref());
        if cached.is_none() {
            let _preload = self.load_genres().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        Ok(filters)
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
        self.list(page, &[("sort", "popular".to_owned())]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(
            page,
            &[
                ("sort", "released".to_owned()),
                ("released", "1".to_owned()),
            ],
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let genres = self.cached_genres().unwrap_or_default();
        let mut pairs: Vec<(&str, String)> = vec![("search", query.to_owned())];
        for (position, param, options, default) in
            [(0, "type", &TYPES[..], 0), (1, "status", &STATUSES[..], 0)]
        {
            let state = selected(filters, position).unwrap_or(default);
            let value = options.get(state).map_or("", |(_, value)| *value);
            if !value.is_empty() {
                pairs.push((param, value.to_owned()));
            }
        }
        let genre_state = selected(filters, 2).unwrap_or(0);
        if let Some(genre) = genre_state.checked_sub(1).and_then(|index| {
            let mut sorted = genres.clone();
            sorted.sort();
            sorted.get(index).cloned()
        }) {
            pairs.push(("genre", genre));
        }
        self.list(page, &pairs).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (manga_id, number) = chapter
            .url
            .split_once('/')
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let body = self
            .api(&format!("mangas/{manga_id}/chapters/{number}"))
            .await?;
        let details: ChapterDetails =
            serde_json::from_slice(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(details
            .pages
            .iter()
            .map(|page| Page {
                index: page.number - 1,
                url: String::new(),
                image_url: Some(page.image_url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

    #[test]
    fn slugs_drop_accents_and_punctuation() {
        let manga = SManga {
            title: Some("Ação & Aventura – Vol. 2".to_owned()),
            ..SManga::default()
        };
        assert_eq!(
            Animy::manga_url(&manga),
            "https://animy.net/manga/acao-aventura-vol-2/"
        );
        let plain = SManga {
            title: Some("One Piece".to_owned()),
            ..SManga::default()
        };
        assert_eq!(
            Animy::manga_url(&plain),
            "https://animy.net/manga/one-piece/"
        );
    }

    #[test]
    fn chapter_urls_use_the_short_number() {
        let chapter = ChapterDto {
            number: 1200.0,
            date: Some("2026-11-27".to_owned()),
        };
        let chapter = chapter.to_chapter(6895);
        assert_eq!(chapter.url, "6895/1200");
        assert_eq!(chapter.name, "Capítulo 1200");
        assert_eq!(chapter.chapter_number, 1200.0);
    }

    #[test]
    fn dates_use_the_sao_paulo_zone() {
        assert_eq!(parse_date("2026-11-27"), 1_795_748_400_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn the_plain_manga_type_is_not_a_genre() {
        assert_eq!(genre(Some("manga"), &["Drama".to_owned()]), "Drama");
        assert_eq!(
            genre(Some("manhwa"), &["Drama".to_owned()]),
            "Drama, manhwa"
        );
        assert_eq!(genre(None, &[]), "");
    }

    #[test]
    fn filters_without_genres_keep_only_the_all_option() {
        let filters = build_filters(None);
        assert_eq!(filters.len(), 3);
        assert!(matches!(
            filters.get(2).unwrap(),
            Filter::Select { values, .. } if values == &vec!["Todos".to_owned()]
        ));
    }
}
