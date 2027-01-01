#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://beta.taimumangas.com";
const API_BASE_URL: &str = "https://api.taimumangas.com/api/v1/reader";
const PAGE_SIZE: i32 = 24;
const CHAPTER_PAGE_SIZE: i32 = 100;

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Todos os status", ""),
    ("Em andamento", "ongoing"),
    ("Finalizada", "finished"),
    ("Hiato", "hiatus"),
    ("Dropada", "dropped"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Todos os tipos", ""),
    ("Manhwa", "manhwa"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Adicionado", "added"),
    ("Atualizado", "updated"),
    ("Avaliação", "rating"),
    ("Título", "title"),
];

const ORDER_OPTIONS: &[(&str, &str)] = &[("Decrescente", "desc"), ("Crescente", "asc")];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("Ação", "acao"),
    ("Adulto", "adulto"),
    ("Apocalíptico", "apocaliptico"),
    ("Artes Marciais", "artes-marciais"),
    ("Aventura", "aventura"),
    ("Comédia", "comedia"),
    ("Crime / Policial", "crime-policial"),
    ("Culinária", "culinaria"),
    ("Cultivação", "cultivacao"),
    ("Cultivo", "cultivo"),
    ("Drama", "drama"),
    ("Escolar", "escolar"),
    ("Esportes", "esportes"),
    ("Estratégia", "estrategia"),
    ("Fantasia", "fantasia"),
    ("Gore", "gore"),
    ("Guerra", "guerra"),
    ("Harém", "harem"),
    ("Histórico", "historico"),
    ("Idol", "idol"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Máfia", "mafia"),
    ("Magia", "magia"),
    ("Mistério", "misterio"),
    ("Murim", "murim"),
    ("Música", "musica"),
    ("Psicologia", "psicologia"),
    ("Reencarnação", "reencarnacao"),
    ("Romance", "romance"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Sobrenatural", "sobrenatural"),
    ("Sobrevivência", "sobrevivencia"),
    ("Superpoderes", "superpoderes"),
    ("Suspense", "suspense"),
    ("Terror", "terror"),
    ("Thriller", "thriller"),
    ("Tragédia", "tragedia"),
    ("Vingança", "vinganca"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];

static MICROSECONDS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\.(\d{3})\d+").ok());
static TIMEZONE_COLON: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([+-]\d{2}):(\d{2})$").ok());

pub struct TaimuMangas {
    info: SourceInfo,
    net: Net,
}

impl TaimuMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 8_914_871_231_496_469_978,
                name: "Taimu Mangas".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Taimu Mangas ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch(&self, url: &str) -> Result<Response, SourceError> {
        let request = Request::get(url).header("Accept", "application/json");
        self.net.send(request).await?.success()
    }

    async fn fetch_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.fetch(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.fetch(url).await?.into_fetched())
    }

    fn library_url(
        page: i32,
        query: Option<&str>,
        filters: &[FilterChange],
        sort: Option<&str>,
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{API_BASE_URL}/library"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut state = FilterState::new();
        for change in filters {
            state.apply(change);
        }
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("per_page", &PAGE_SIZE.to_string());
            pairs.append_pair("adult", "true");
            if let Some(query) = query.filter(|query| !query.trim().is_empty()) {
                pairs.append_pair("q", query.trim());
            }
            if let Some(sort) = sort {
                pairs.append_pair("sort", sort);
                pairs.append_pair("order", "desc");
            } else {
                if let Some((_, value)) = STATUS_OPTIONS.get(state.status)
                    && !value.is_empty()
                {
                    pairs.append_pair("status", value);
                }
                if let Some((_, value)) = TYPE_OPTIONS.get(state.kind)
                    && !value.is_empty()
                {
                    pairs.append_pair("type", value);
                }
                if let Some((_, value)) = SORT_OPTIONS.get(state.sort)
                    && !value.is_empty()
                {
                    pairs.append_pair("sort", value);
                }
                if let Some((_, value)) = ORDER_OPTIONS.get(state.order)
                    && !value.is_empty()
                {
                    pairs.append_pair("order", value);
                }
                let genres = state.included_genres();
                if !genres.is_empty() {
                    pairs.append_pair("genres", &genres.join(","));
                }
            }
        }
        Ok(url)
    }

    async fn fetch_library(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let result: LibraryResponse = self.fetch_json(url.as_str()).await?;
        Ok(MangasPage {
            mangas: result
                .items
                .into_iter()
                .map(SeriesSummary::into_manga)
                .collect(),
            has_next_page: result.page.saturating_mul(result.per_page) < result.total,
        })
    }

    async fn fetch_chapters(&self, identifier: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let response: ChapterListResponse = self
                .fetch_json(&format!(
                    "{API_BASE_URL}/series/{identifier}/chapters?page={page}&per_page={CHAPTER_PAGE_SIZE}&order=desc"
                ))
                .await?;
            chapters.extend(response.items.iter().map(ChapterSummary::to_schapter));
            if !response.has_more {
                break;
            }
            page = response.page + 1;
        }
        Ok(chapters)
    }
}

#[async_trait]
impl Source for TaimuMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Status", STATUS_OPTIONS, 0),
            select_filter("Tipo", TYPE_OPTIONS, 0),
            select_filter("Ordenar por", SORT_OPTIONS, 1),
            select_filter("Ordem", ORDER_OPTIONS, 0),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Group {
                name: "Gêneros".to_owned(),
                filters: GENRE_OPTIONS
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: (*name).to_owned(),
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
        let url = Self::library_url(page, None, &[], Some("rating"))?;
        self.fetch_library(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let result: UpdatesResponse = self
            .fetch_json(&format!(
                "{API_BASE_URL}/updates?page={page}&per_page={PAGE_SIZE}&adult_mode=true"
            ))
            .await?;
        Ok(MangasPage {
            mangas: result
                .items
                .into_iter()
                .map(|item| make_manga(item.identifier, item.title, item.cover))
                .collect(),
            has_next_page: result.has_more,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::library_url(page, Some(query), filters, None)?;
        self.fetch_library(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let identifier = extract_identifier(&manga.url);
        let details = if fetch_details {
            let story: SeriesDetail = self
                .fetch_json(&format!("{API_BASE_URL}/series/{identifier}"))
                .await?;
            story.into_manga()
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&identifier).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url =
            manga.map(|manga| format!("{BASE_URL}/series/{}", extract_identifier(&manga.url)));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/reader/{}",
                    extract_identifier(&chapter.url)
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let identifier = extract_identifier(&chapter.url);
        let detail: ChapterDetailResponse = self
            .fetch_json(&format!("{API_BASE_URL}/chapters/{identifier}?adult=true"))
            .await?;
        let mut pages = detail.pages;
        pages.sort_by_key(|page| page.number);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing image url".to_owned())),
        }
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

#[derive(Deserialize)]
struct LibraryResponse {
    #[serde(default)]
    items: Vec<SeriesSummary>,
    #[serde(default = "default_page")]
    page: i32,
    #[serde(default)]
    per_page: i32,
    #[serde(default)]
    total: i32,
}

fn default_page() -> i32 {
    1
}

#[derive(Deserialize)]
struct SeriesSummary {
    identifier: String,
    title: String,
    cover: Option<String>,
    status: Option<String>,
}

impl SeriesSummary {
    fn into_manga(self) -> SManga {
        let mut manga = make_manga(self.identifier, self.title, self.cover);
        manga.status = parse_status(self.status.as_deref());
        manga
    }
}

#[derive(Deserialize)]
struct UpdatesResponse {
    #[serde(default)]
    items: Vec<UpdateSummary>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct UpdateSummary {
    #[serde(rename = "series_identifier")]
    identifier: String,
    #[serde(rename = "series_title")]
    title: String,
    #[serde(rename = "series_cover")]
    cover: Option<String>,
}

#[derive(Deserialize)]
struct SeriesDetail {
    identifier: String,
    title: String,
    #[serde(default)]
    adult: bool,
    #[serde(default)]
    artists: Vec<NameId>,
    #[serde(default)]
    authors: Vec<NameId>,
    cover: Option<String>,
    #[serde(default)]
    genres: Vec<Genre>,
    group: Option<GroupInfo>,
    status: Option<String>,
    synopsis: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl SeriesDetail {
    fn into_manga(self) -> SManga {
        let author = if self.authors.is_empty() {
            None
        } else {
            Some(
                self.authors
                    .iter()
                    .map(|author| author.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        let artist = if self.artists.is_empty() {
            None
        } else {
            Some(
                self.artists
                    .iter()
                    .map(|artist| artist.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        let genre = if self.genres.is_empty() {
            None
        } else {
            Some(
                self.genres
                    .iter()
                    .map(|genre| genre.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        let mut description = String::new();
        if let Some(synopsis) = self.synopsis.filter(|synopsis| !synopsis.trim().is_empty()) {
            description.push_str(&synopsis);
        }
        let original_language = self
            .kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned);
        if let Some(kind) = self.kind.filter(|kind| !kind.trim().is_empty()) {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Tipo: ");
            description.push_str(&kind);
        }
        if let Some(group) = self
            .group
            .map(|group| group.name)
            .filter(|name| !name.trim().is_empty())
        {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Scanlator: ");
            description.push_str(&group);
        }
        if self.adult {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Conteudo adulto");
        }
        SManga {
            url: self.identifier,
            title: Some(self.title),
            artist,
            author,
            description: (!description.is_empty()).then_some(description),
            original_language,
            genres: self.genres.iter().map(|g| g.name.clone()).collect(),
            genre,
            status: parse_status(self.status.as_deref()),
            thumbnail_url: self.cover,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct NameId {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct GroupInfo {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Genre {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct ChapterListResponse {
    #[serde(default)]
    items: Vec<ChapterSummary>,
    #[serde(default)]
    has_more: bool,
    #[serde(default = "default_page")]
    page: i32,
}

#[derive(Deserialize)]
struct ChapterSummary {
    identifier: String,
    #[serde(default)]
    number: Value,
    #[serde(rename = "published_at")]
    published_at: Option<String>,
}

impl ChapterSummary {
    fn to_schapter(&self) -> SChapter {
        let number_text = match &self.number {
            Value::String(value) => value.clone(),
            Value::Null => String::new(),
            other @ (Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
                other.to_string()
            }
        };
        let chapter_number = match &self.number {
            Value::Number(number) => number.as_f64().map_or(-1.0, |number| {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32 (ADR-010)"
                )]
                {
                    number as f32
                }
            }),
            Value::String(value) => value.parse::<f32>().unwrap_or(-1.0),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => -1.0,
        };
        SChapter {
            url: self.identifier.clone(),
            name: format!("Capitulo {number_text}"),
            number: Some(ext_common::metadata::chapter_number_string(
                number_text.parse().ok().unwrap_or(f64::NAN),
            )),
            chapter_number,
            scanlator: None,
            date_upload: parse_date(self.published_at.as_deref()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDetailResponse {
    #[serde(default)]
    pages: Vec<PageInfo>,
}

#[derive(Deserialize)]
struct PageInfo {
    url: String,
    #[serde(default)]
    number: i32,
}

fn make_manga(identifier: String, title: String, cover: Option<String>) -> SManga {
    SManga {
        url: identifier,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: cover,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn select_filter(name: &str, options: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default,
    }
}

struct FilterState {
    status: usize,
    kind: usize,
    sort: usize,
    order: usize,
    genres: Vec<bool>,
}

impl FilterState {
    fn new() -> Self {
        Self {
            status: 0,
            kind: 0,
            sort: 1,
            order: 0,
            genres: vec![false; GENRE_OPTIONS.len()],
        }
    }

    fn apply(&mut self, change: &FilterChange) {
        if change.position == 5 {
            if let Some(inner) = change.group_change.as_deref()
                && let Some(checked) = inner.check_box_state
                && let Ok(position) = usize::try_from(inner.position)
                && let Some(slot) = self.genres.get_mut(position)
            {
                *slot = checked;
            }
            return;
        }
        let Some(index) = change
            .select_state
            .and_then(|state| usize::try_from(state).ok())
        else {
            return;
        };
        match change.position {
            0 => self.status = index,
            1 => self.kind = index,
            2 => self.sort = index,
            3 => self.order = index,
            _ => {}
        }
    }

    fn included_genres(&self) -> Vec<String> {
        GENRE_OPTIONS
            .iter()
            .zip(&self.genres)
            .filter(|(_, included)| **included)
            .map(|((_, slug), _)| (*slug).to_owned())
            .collect()
    }
}

fn extract_identifier(url: &str) -> String {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_owned()
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("finished") => 2,
        Some("hiatus") => 6,
        Some("dropped") => 5,
        _ => 0,
    }
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.filter(|raw| !raw.trim().is_empty()) else {
        return 0;
    };
    let mut normalized = raw.trim().to_owned();
    if let Some(regex) = MICROSECONDS.as_ref() {
        normalized = regex.replace_all(&normalized, ".$1").into_owned();
    }
    if let Some(regex) = TIMEZONE_COLON.as_ref() {
        normalized = regex.replace_all(&normalized, "$1$2").into_owned();
    }
    if let Ok(date) = DateTime::parse_from_rfc3339(&normalized) {
        return date.timestamp_millis();
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S%.3fZ",
        "%Y-%m-%dT%H:%M:%SZ",
        "%Y-%m-%dT%H:%M:%S%.3f%z",
        "%Y-%m-%dT%H:%M:%S%z",
    ] {
        if let Ok(date) = DateTime::parse_from_str(&normalized, format) {
            return date.timestamp_millis();
        }
        if let Ok(naive) = NaiveDateTime::parse_from_str(&normalized, format) {
            return Utc.from_utc_datetime(&naive).timestamp_millis();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_come_from_the_last_path_segment() {
        assert_eq!(extract_identifier("568476022087"), "568476022087");
        assert_eq!(extract_identifier("/series/568476022087/"), "568476022087");
    }

    #[test]
    fn dates_accept_utc_and_offset_forms() {
        assert_eq!(
            parse_date(Some("2026-05-15T00:13:30.615Z")),
            1_778_804_010_615
        );
        assert_eq!(
            parse_date(Some("2026-05-15T00:13:30.615000Z")),
            1_778_804_010_615
        );
        assert_eq!(
            parse_date(Some("2026-05-15T03:13:30.615+03:00")),
            1_778_804_010_615
        );
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn genre_state_collects_included_slugs() {
        let mut state = FilterState::new();
        *state.genres.first_mut().unwrap() = true;
        *state.genres.get_mut(2).unwrap() = true;
        assert_eq!(state.included_genres(), vec!["acao", "apocaliptico"]);
    }
}
