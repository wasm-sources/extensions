#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://spicyseries.com";
const API_URL: &str = "https://back.spicyseries.com";
const SOURCE_ID: i64 = 2_665_002_677_795_338_092;
const PAGE_SIZE: i32 = 12;
const ID_POPULAR: &str = "6";
const ID_LATEST: &str = "3";
const SORT_DEFAULT_INDEX: i32 = 1;

const SORT_VALUES: &[(&str, &str)] = &[
    ("Nombre", "2"),
    ("Actualización", "3"),
    ("Recientemente agregados", "4"),
    ("N° capítulos", "5"),
    ("N° seguidores", "6"),
];

const ORIGINS: &[(&str, &str)] = &[
    ("Manhwa", "2"),
    ("Manhua", "3"),
    ("Manga", "4"),
    ("Webtoon", "1"),
    ("Novela", "9"),
    ("Manhwa +19", "5"),
    ("+19 Sin Censura", "6"),
    ("BL Sin Censura", "7"),
    ("Manhwa BL", "8"),
    ("Manhua BL", "10"),
    ("Novela visual", "11"),
];

const GENRES: &[(&str, &str)] = &[
    ("Accion", "1"),
    ("Adulto", "56"),
    ("Animación", "3"),
    ("Apocaliptico", "4"),
    ("Artes Marciales", "23"),
    ("Aventura", "2"),
    ("Bestias", "64"),
    ("Boys Love", "5"),
    ("Boys Love", "61"),
    ("Ciberpunk", "8"),
    ("Ciencia Ficción", "36"),
    ("Comedia", "6"),
    ("Crimen", "7"),
    ("Demonios", "9"),
    ("Deporte", "39"),
    ("Dragones", "63"),
    ("Drama", "10"),
    ("Ecchi", "11"),
    ("Extranjero", "14"),
    ("Familia", "12"),
    ("Fantasia", "13"),
    ("Fantasmas", "62"),
    ("Género Bender", "15"),
    ("Girls Love", "16"),
    ("Gore", "17"),
    ("Guerra", "47"),
    ("Harem", "18"),
    ("Historia", "19"),
    ("Horror", "20"),
    ("Isekai", "53"),
    ("Magia", "22"),
    ("Mazmorra", "49"),
    ("Mecha", "24"),
    ("Militar", "25"),
    ("Misterio", "26"),
    ("Musica", "27"),
    ("Niños", "21"),
    ("Oeste", "48"),
    ("Parodia", "28"),
    ("Policiaco", "29"),
    ("Psicológico", "30"),
    ("Realidad", "31"),
    ("Realidad Virtual", "46"),
    ("Recuentos de la vida", "37"),
    ("Reencarnación", "32"),
    ("Regresion", "52"),
    ("Regresión", "58"),
    ("Romance", "33"),
    ("Samurái", "34"),
    ("Sistemas", "50"),
    ("Smut", "57"),
    ("Supernatural", "40"),
    ("Superpoderes", "41"),
    ("Supervivencia", "42"),
    ("Telenovela", "38"),
    ("Thriller", "43"),
    ("Tragedia", "44"),
    ("Transmigración", "59"),
    ("Vampiros", "45"),
    ("Venganza", "51"),
    ("Vida Escolar", "35"),
    ("Video Juegos", "54"),
    ("Villana", "55"),
];

const STATES: &[(&str, &str)] = &[
    ("En emisión", "1"),
    ("En pausa", "2"),
    ("Abandonado", "3"),
    ("Finalizado", "4"),
    ("Cancelado", "5"),
];

pub struct SpicyScan {
    info: SourceInfo,
    net: Net,
}

impl SpicyScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Spicy Scan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Spicy Scan ({})", lang.to_uppercase()),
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

fn filter_url_pairs(page: i32, order_by: &str) -> Vec<(String, String)> {
    vec![
        ("page".to_owned(), page.to_string()),
        ("limit".to_owned(), PAGE_SIZE.to_string()),
        ("orderBy".to_owned(), order_by.to_owned()),
        ("sort".to_owned(), "desc".to_owned()),
        ("gendersId".to_owned(), String::new()),
        ("origin".to_owned(), String::new()),
        ("state".to_owned(), String::new()),
        ("loading".to_owned(), "true".to_owned()),
    ]
}

fn set_pair(pairs: &mut Vec<(String, String)>, key: &str, value: &str) {
    pairs.retain(|(existing, _)| existing != key);
    pairs.push((key.to_owned(), value.to_owned()));
}

fn url_with_pairs(path: &str, pairs: &[(String, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(path).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(key, value);
        }
    }
    Ok(url)
}

fn sort_value(index: i32) -> &'static str {
    SORT_VALUES
        .get(usize::try_from(index).unwrap_or(usize::MAX))
        .map_or(ID_LATEST, |(_, value)| *value)
}

fn selected_values(entries: &'static [(&'static str, &'static str)], selected: &[bool]) -> String {
    entries
        .iter()
        .enumerate()
        .filter(|(index, _)| selected.get(*index).copied().unwrap_or(false))
        .map(|(_, (_, value))| *value)
        .collect::<Vec<_>>()
        .join(",")
}

struct MultiFilter {
    key: &'static str,
    entries: &'static [(&'static str, &'static str)],
    selected: Vec<bool>,
}

struct SearchStates {
    sort: SortSelection,
    origin: MultiFilter,
    genre: MultiFilter,
    state: MultiFilter,
}

impl Default for SearchStates {
    fn default() -> Self {
        Self {
            sort: SortSelection {
                index: SORT_DEFAULT_INDEX,
                ascending: false,
            },
            origin: MultiFilter {
                key: "origin",
                entries: ORIGINS,
                selected: vec![false; ORIGINS.len()],
            },
            genre: MultiFilter {
                key: "gendersId",
                entries: GENRES,
                selected: vec![false; GENRES.len()],
            },
            state: MultiFilter {
                key: "state",
                entries: STATES,
                selected: vec![false; STATES.len()],
            },
        }
    }
}

fn apply_group(change: &FilterChange, filter: &mut MultiFilter) {
    if let Some(group) = change.group_change.as_deref()
        && let Ok(index) = usize::try_from(group.position)
        && let Some(slot) = filter.selected.get_mut(index)
        && let Some(value) = group.check_box_state
    {
        *slot = value;
    }
}

fn apply_changes(states: &mut SearchStates, filters: &[FilterChange]) {
    for change in filters {
        let Ok(position) = usize::try_from(change.position) else {
            continue;
        };
        match position {
            1 => {
                if let Some(sort) = change.sort_state {
                    states.sort = sort;
                }
            }
            3 => apply_group(change, &mut states.origin),
            4 => apply_group(change, &mut states.genre),
            5 => apply_group(change, &mut states.state),
            _ => {}
        }
    }
}

fn build_search_url(page: i32, query: &str, states: &SearchStates) -> Result<Url, SourceError> {
    if !query.is_empty() {
        if query.chars().count() < 2 {
            return Err(SourceError::Other(
                "Escribe al menos 2 caracteres para buscar".to_owned(),
            ));
        }
        let pairs = vec![("query".to_owned(), query.to_owned())];
        return url_with_pairs(&format!("{API_URL}/home/buscar"), &pairs);
    }
    let mut pairs = filter_url_pairs(page, ID_LATEST);
    let direction = if states.sort.ascending { "asc" } else { "desc" };
    set_pair(&mut pairs, "orderBy", sort_value(states.sort.index));
    set_pair(&mut pairs, "sort", direction);
    for filter in [&states.origin, &states.genre, &states.state] {
        let value = selected_values(filter.entries, &filter.selected);
        if !value.is_empty() {
            set_pair(&mut pairs, filter.key, &value);
        }
    }
    url_with_pairs(&format!("{API_URL}/filtrar"), &pairs)
}

#[derive(Deserialize)]
struct FilterResponseDto {
    data: Vec<MangaDto>,
    meta: FilterMetaDto,
}

#[derive(Deserialize)]
struct FilterMetaDto {
    current_page: i32,
    last_page: i32,
}

impl FilterResponseDto {
    fn to_mangas_page(&self) -> MangasPage {
        MangasPage {
            mangas: self.data.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: self.meta.current_page < self.meta.last_page,
        }
    }
}

#[derive(Deserialize)]
struct SeriesResponseDto {
    serie: MangaDto,
}

#[derive(Deserialize)]
struct PagesResponseDto {
    pageches: Value,
}

#[derive(Deserialize)]
struct MangaDto {
    name: String,
    slug: String,
    #[serde(default)]
    sinopsis: Option<String>,
    #[serde(rename = "urlImg")]
    thumbnail_url: String,
    #[serde(rename = "stateId", default)]
    state_id: Option<i32>,
    #[serde(default)]
    genders: Option<Vec<GenreDto>>,
    #[serde(default)]
    chapters: Option<Vec<ChapterDto>>,
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.thumbnail_url.clone()),
            ..SManga::default()
        }
    }

    fn to_smanga_details(&self) -> SManga {
        let status = state_code(self.state_id);
        let mut manga = self.to_smanga();
        manga.description.clone_from(&self.sinopsis);
        manga.status = status;
        manga.genre = self.genders.as_ref().map(|genres| {
            genres
                .iter()
                .map(|genre| genre.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        });
        manga.update_strategy = if status == 2 {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        };
        manga.initialized = true;
        manga
    }

    fn to_chapter_list(&self) -> Vec<SChapter> {
        self.chapters.as_ref().map_or_default(|chapters| {
            chapters
                .iter()
                .map(|chapter| chapter.to_schapter(&self.slug))
                .collect()
        })
    }
}

fn state_code(state: Option<i32>) -> i32 {
    match state {
        Some(1) => 1,
        Some(2) => 6,
        Some(3 | 5) => 5,
        Some(4) => 2,
        _ => 0,
    }
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    num: f32,
    slug: String,
    #[serde(rename = "createdAt")]
    created_at: String,
}

impl ChapterDto {
    fn to_schapter(&self, manga_slug: &str) -> SChapter {
        SChapter {
            url: format!("{manga_slug}/{}", self.slug),
            name: format!("Capítulo {}", self.num),
            chapter_number: self.num,
            date_upload: parse_instant(&self.created_at),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterImagesDto {
    #[serde(rename = "urlImg")]
    raw_images: String,
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |datetime| datetime.timestamp_millis())
}

fn page_list_from(pages: &Value) -> Result<Vec<Page>, SourceError> {
    let page = match pages {
        Value::Array(items) => items.first().cloned().unwrap_or(Value::Null),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_)) => other.clone(),
    };
    if page.is_null() {
        return Ok(Vec::new());
    }
    let dto: ChapterImagesDto =
        serde_json::from_value(page).map_err(|error| SourceError::Other(error.to_string()))?;
    let images: Vec<String> = serde_json::from_str(&dto.raw_images)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(images
        .into_iter()
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        })
        .collect())
}

#[async_trait]
impl Source for SpicyScan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let group = |name: &str, entries: &'static [(&'static str, &'static str)]| Filter::Group {
            name: name.to_owned(),
            filters: entries
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        };
        Ok(vec![
            Filter::Header {
                name: "Los filtros no se aplican a la búsqueda por texto".to_owned(),
            },
            Filter::Sort {
                name: "Ordenar por".to_owned(),
                values: SORT_VALUES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: SORT_DEFAULT_INDEX,
                    ascending: false,
                }),
            },
            Filter::Separator {
                name: String::new(),
            },
            group("Origen", ORIGINS),
            group("Géneros", GENRES),
            group("Estado", STATES),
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
        let url = url_with_pairs(
            &format!("{API_URL}/filtrar"),
            &filter_url_pairs(page, ID_POPULAR),
        )?;
        let response: FilterResponseDto = self.get_json(url.to_string()).await?;
        Ok(response.to_mangas_page())
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = url_with_pairs(
            &format!("{API_URL}/filtrar"),
            &filter_url_pairs(page, ID_LATEST),
        )?;
        let response: FilterResponseDto = self.get_json(url.to_string()).await?;
        Ok(response.to_mangas_page())
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut states = SearchStates::default();
        apply_changes(&mut states, filters);
        let url = build_search_url(page, query, &states)?;
        if !query.is_empty() {
            let result: Vec<MangaDto> = self.get_json(url.to_string()).await?;
            return Ok(MangasPage {
                mangas: result.iter().map(MangaDto::to_smanga).collect(),
                has_next_page: false,
            });
        }
        let response: FilterResponseDto = self.get_json(url.to_string()).await?;
        Ok(response.to_mangas_page())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response: SeriesResponseDto = self
            .get_json(format!("{API_URL}/serie/{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: response.serie.to_smanga_details(),
            chapters: response.serie.to_chapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/comic/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/comic/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: PagesResponseDto = self
            .get_json(format!("{API_URL}/serie/{}/", chapter.url))
            .await?;
        page_list_from(&response.pageches)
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
    fn builds_default_search_url_with_sort_moved_last() {
        let url = build_search_url(1, "", &SearchStates::default()).unwrap();
        assert_eq!(
            url.as_str(),
            "https://back.spicyseries.com/filtrar?page=1&limit=12&gendersId=&origin=&state=&loading=true&orderBy=3&sort=desc"
        );
    }

    #[test]
    fn builds_search_url_with_selected_filters() {
        let mut states = SearchStates {
            sort: SortSelection {
                index: 4,
                ascending: true,
            },
            ..SearchStates::default()
        };
        *states.origin.selected.first_mut().unwrap() = true;
        *states.genre.selected.get_mut(1).unwrap() = true;
        *states.genre.selected.get_mut(2).unwrap() = true;
        let url = build_search_url(1, "", &states).unwrap();
        assert_eq!(
            url.as_str(),
            "https://back.spicyseries.com/filtrar?page=1&limit=12&state=&loading=true&orderBy=6&sort=asc&origin=2&gendersId=56%2C3"
        );
    }

    #[test]
    fn builds_text_search_url() {
        let url = build_search_url(2, "love", &SearchStates::default()).unwrap();
        assert_eq!(
            url.as_str(),
            "https://back.spicyseries.com/home/buscar?query=love"
        );
    }

    #[test]
    fn rejects_short_queries() {
        assert!(build_search_url(1, "a", &SearchStates::default()).is_err());
    }

    #[test]
    fn maps_states() {
        assert_eq!(state_code(Some(1)), 1);
        assert_eq!(state_code(Some(2)), 6);
        assert_eq!(state_code(Some(3)), 5);
        assert_eq!(state_code(Some(4)), 2);
        assert_eq!(state_code(Some(5)), 5);
        assert_eq!(state_code(None), 0);
    }

    #[test]
    fn parses_created_at() {
        assert_eq!(
            parse_instant("2026-02-21T19:42:43.000+00:00"),
            1_771_702_963_000
        );
        assert_eq!(parse_instant("nope"), 0);
    }

    #[test]
    fn uses_first_pageches_entry() {
        let value = serde_json::json!([{ "urlImg": "[]", "chapterId": 1 }]);
        assert_eq!(page_list_from(&value).unwrap().len(), 0);
        let value = serde_json::json!({ "urlImg": "[\"a\",\"b\"]" });
        assert_eq!(page_list_from(&value).unwrap().len(), 2);
    }
}
