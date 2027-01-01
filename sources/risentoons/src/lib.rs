#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://risentoons.xyz";
const API_URL: &str = "https://risentoons.xyz/api";
const SOURCE_ID: i64 = 4_905_131_080_278_546_043;
const PAGE_LIMIT: i32 = 24;
const CLIENT_HEADER: (&str, &str) = ("X-Rip-Client", "V6");
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const DROPPED: i32 = 7;
const ON_HIATUS: i32 = 6;

const SORTS: &[(&str, &str); 5] = &[
    ("Atualizados", ""),
    ("Populares", "views"),
    ("Avaliação", "rating"),
    ("Título", "title"),
    ("Adicionados", "created_at"),
];
const TYPES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Mangá", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Em andamento", "ongoing"),
    ("Completo", "completed"),
    ("Hiato", "hiatus"),
    ("Cancelado", "dropped"),
];

pub struct Risentoons {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

#[derive(Deserialize)]
struct MangaList {
    data: Vec<Manga>,
    page: i32,
    limit: i32,
    total: i32,
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
struct Manga {
    slug: String,
    title: String,
    #[serde(default)]
    cover_image: Option<String>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    alternative_names: Vec<AlternativeName>,
}

#[derive(Deserialize)]
struct AlternativeName {
    name: String,
}

#[derive(Deserialize)]
struct ChapterList {
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
struct Chapter {
    id: String,
    number: f64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct PageList {
    pages: Vec<PageEntry>,
}

#[derive(Deserialize)]
struct PageEntry {
    page_number: i32,
    image_url: String,
}

#[derive(Default)]
struct SearchState {
    sort: String,
    kind: String,
    status: String,
}

fn missing(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn okhttp_encode(input: &str) -> String {
    const EXCLUDED: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '=', '+', '%'];
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = char::from(*byte);
        if ch.is_ascii_graphic() && !EXCLUDED.contains(&ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn option_pairs(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Ordenar por".to_owned(),
            values: option_pairs(SORTS),
            default: 0,
        },
        Filter::Select {
            name: "Tipo".to_owned(),
            values: option_pairs(TYPES),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: option_pairs(STATUSES),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn selected(options: &[(&str, &str)], changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| options.get(index))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn search_state(changes: &[FilterChange]) -> SearchState {
    SearchState {
        sort: selected(SORTS, changes, 0),
        kind: selected(TYPES, changes, 1),
        status: selected(STATUSES, changes, 2),
    }
}

fn chapter_number_text(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

fn chapter_number(number: f64) -> f32 {
    chapter_number_text(number).parse::<f32>().unwrap_or(0.0)
}

fn manga_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => ONGOING,
        Some("completed") => COMPLETED,
        Some("hiatus") => ON_HIATUS,
        Some("dropped") => DROPPED,
        _ => 0,
    }
}

fn manga_to_smanga(manga: Manga) -> SManga {
    let genre = manga.genres.join(", ");
    let mut description = String::new();
    if let Some(synopsis) = &manga.synopsis {
        description.push_str(synopsis);
    }
    if !manga.alternative_names.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Nomes alternativos:\n");
        let names: Vec<String> = manga
            .alternative_names
            .iter()
            .map(|alternative| format!("• {}", alternative.name))
            .collect();
        description.push_str(&names.join("\n"));
    }
    SManga {
        url: manga.slug,
        title: Some(manga.title),
        thumbnail_url: manga.cover_image.map(|cover| format!("{BASE_URL}{cover}")),
        author: manga.author.filter(|author| !author.trim().is_empty()),
        artist: manga.artist.filter(|artist| !artist.trim().is_empty()),
        genre: Some(genre),
        alt_titles: manga
            .alternative_names
            .iter()
            .map(|v| v.name.clone())
            .collect(),
        description: Some(description).filter(|text| !text.is_empty()),
        status: manga_status(manga.status.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    }
}

fn parse_datetime(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%dT%H:%M:%S%.f")
        .map_or(0, |datetime| datetime.and_utc().timestamp_millis())
}

fn chapter_to_schapter(chapter: Chapter, slug: &str) -> SChapter {
    let number_text = chapter_number_text(chapter.number);
    let name = chapter
        .title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| format!("Capítulo {number_text}"));
    SChapter {
        url: format!(
            "/biblioteca/{slug}/{number_text}/read?chapter={}",
            chapter.id
        ),
        name,
        number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
        chapter_number: chapter_number(chapter.number),
        date_upload: parse_datetime(chapter.created_at.as_deref()),
        ..SChapter::default()
    }
}

impl Risentoons {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Risentoons".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Risentoons ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn list_mangas(
        &self,
        page: i32,
        state: &SearchState,
        query: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{API_URL}/mangas?limit={PAGE_LIMIT}&page={page}");
        if !query.trim().is_empty() {
            url.push_str("&search=");
            url.push_str(&okhttp_encode(query.trim()));
        }
        for (key, value) in [
            ("sort", state.sort.as_str()),
            ("type_filter", state.kind.as_str()),
            ("status", state.status.as_str()),
        ] {
            if value.is_empty() {
                continue;
            }
            url.push('&');
            url.push_str(key);
            url.push('=');
            url.push_str(value);
        }
        let listing: MangaList = self.get_json(&url).await?;
        let mangas = listing.data.into_iter().map(manga_to_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: listing.page * listing.limit < listing.total,
        })
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header(CLIENT_HEADER.0, CLIENT_HEADER.1))
            .await?
            .success()?;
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

    async fn manga_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let data: Data<Manga> = self.get_json(&format!("{API_URL}/mangas/{slug}")).await?;
        Ok(manga_to_smanga(data.data))
    }

    async fn chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let listing: ChapterList = self
            .get_json(&format!("{API_URL}/mangas/{slug}/chapters?order=desc"))
            .await?;
        Ok(listing
            .chapters
            .into_iter()
            .map(|chapter| chapter_to_schapter(chapter, slug))
            .collect())
    }
}

#[async_trait]
impl Source for Risentoons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        let state = SearchState {
            sort: SORTS[1].1.to_owned(),
            ..SearchState::default()
        };
        self.list_mangas(page, &state, "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_mangas(page, &SearchState::default(), "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = search_state(filters);
        self.list_mangas(page, &state, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let mut fetched = self.manga_details(&manga.url).await?;
            fetched.initialized = true;
            fetched
        } else {
            manga.clone()
        };
        let chapter_list = if fetch_chapters {
            self.chapter_list(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let full = format!("{BASE_URL}{}", chapter.url);
        let url = Url::parse(&full).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapter_id = url
            .query_pairs()
            .find(|(key, _)| key.as_ref() == "chapter")
            .map(|(_, value)| value.into_owned())
            .ok_or_else(|| missing("missing chapter id"))?;
        let listing: PageList = self
            .get_json(&format!("{API_URL}/mangas/chapters/{chapter_id}/pages"))
            .await?;
        let mut pages = listing.pages;
        pages.sort_by_key(|entry| entry.page_number);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, entry)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{}", entry.image_url)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| missing("missing image url"))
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
    fn chapter_numbers_drop_the_trailing_zero() {
        assert_eq!(chapter_number_text(214.0), "214");
        assert_eq!(chapter_number_text(12.5), "12.5");
        assert_eq!(chapter_number(214.0), 214.0);
    }

    #[test]
    fn chapter_urls_carry_the_chapter_id() {
        let chapter = Chapter {
            id: "ch_abc".to_owned(),
            number: 214.0,
            title: None,
            created_at: Some("2024-01-01T00:00:00".to_owned()),
        };
        let schapter = chapter_to_schapter(chapter, "slug");
        assert_eq!(schapter.url, "/biblioteca/slug/214/read?chapter=ch_abc");
        assert_eq!(schapter.name, "Capítulo 214");
        assert_eq!(schapter.date_upload, 1_704_067_200_000);
    }

    #[test]
    fn select_filters_default_to_no_parameter() {
        let state = search_state(&[
            FilterChange {
                position: 1,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(3),
                ..FilterChange::default()
            },
        ]);
        assert_eq!(state.kind, "manhwa");
        assert_eq!(state.status, "hiatus");
        assert_eq!(state.sort, "");
    }
}
