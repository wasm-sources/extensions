#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lector-mangas.lat";
const API_URL: &str = "https://api.zerocomics.net/api";
const SOURCE_ID: i64 = 7_178_038_133_263_703_638;

const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;

const SORTS: [(&str, Option<&str>); 4] = [
    ("Actualización", None),
    ("Popularidad", Some("views")),
    ("Valoración", Some("rating")),
    ("Recientes", Some("created_at")),
];
const STATUSES: [(&str, Option<&str>); 3] = [
    ("Todos", None),
    ("En emisión", Some("En emisión")),
    ("Finalizado", Some("Finalizado")),
];

#[derive(Deserialize)]
struct SeriesList {
    data: Vec<Series>,
    meta: Option<Meta>,
}

impl SeriesList {
    fn has_next_page(&self) -> bool {
        self.meta
            .as_ref()
            .is_some_and(|meta| meta.current_page < meta.last_page)
    }
}

#[derive(Deserialize)]
struct Meta {
    current_page: i64,
    last_page: i64,
}

#[derive(Deserialize)]
struct SeriesDetails {
    data: Series,
}

#[derive(Deserialize)]
struct Series {
    id: i64,
    slug: String,
    titulo: String,
    titulo_alternativo: Option<String>,
    sinopsis: Option<String>,
    portada: Option<String>,
    tipo: Option<String>,
    estado: Option<String>,
    #[serde(default)]
    generos: Vec<String>,
    grupo: Option<Group>,
    #[serde(default)]
    capitulos: Vec<Chapter>,
}

impl Series {
    fn to_manga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.titulo.clone()),
            thumbnail_url: self.portada.clone(),
            memo: Map::from_iter([("slug".to_owned(), Value::String(self.slug.clone()))]),
            ..SManga::default()
        }
    }

    fn to_manga_details(&self) -> SManga {
        let mut manga = self.to_manga();
        manga.genre = Some(
            std::iter::once(self.tipo.clone())
                .flatten()
                .chain(self.generos.iter().cloned())
                .collect::<Vec<_>>()
                .join(", "),
        );
        manga.description = Some(self.description());
        manga.alt_titles = self.titulo_alternativo.clone().into_iter().collect();
        manga.extra_info = self
            .grupo
            .iter()
            .map(|g| ext_common::api::ExtraInfo {
                label: "Grupo".into(),
                value: g.nombre.clone(),
            })
            .collect();
        manga.status = match self.estado.as_deref().map(str::to_lowercase).as_deref() {
            Some("en emisión") => ONGOING,
            Some("finalizado") => COMPLETED,
            _ => UNKNOWN,
        };
        manga.initialized = true;
        manga
    }

    fn description(&self) -> String {
        let mut out = self.sinopsis.clone().unwrap_or_default();
        if let Some(alternative) = self
            .titulo_alternativo
            .as_deref()
            .filter(|alternative| !alternative.trim().is_empty())
        {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("Nombres alternativos: ");
            out.push_str(alternative);
        }
        if let Some(group) = &self.grupo {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("Grupo: ");
            out.push_str(&group.nombre);
        }
        out
    }
}

#[derive(Deserialize)]
struct Group {
    nombre: String,
}

#[derive(Deserialize)]
struct Chapter {
    id: i64,
    numero: Value,
    titulo: Option<String>,
    publicado_en: Option<String>,
}

fn primitive_content(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Array(_)
        | Value::Object(_)) => other.to_string(),
    }
}

impl Chapter {
    fn to_chapter(&self, series_slug: &str) -> SChapter {
        let number = primitive_content(&self.numero);
        let mut name = format!("Capítulo {number}");
        if let Some(title) = self
            .titulo
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: self.id.to_string(),
            name,
            number: number
                .parse()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            date_upload: self
                .publicado_en
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            memo: Map::from_iter([
                ("series".to_owned(), Value::String(series_slug.to_owned())),
                ("number".to_owned(), Value::String(number)),
            ]),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterPages {
    data: ChapterPagesData,
}

#[derive(Deserialize)]
struct ChapterPagesData {
    paginas: Vec<String>,
}

pub struct LectorMangaLat {
    info: SourceInfo,
    net: Net,
}

fn query_value(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn memo_string(memo: &Map<String, Value>, key: &str) -> Result<String, SourceError> {
    memo.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("missing memo.{key}")))
}

impl LectorMangaLat {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LectorManga.lat".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("LectorManga.lat ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        sort: Option<&str>,
        status: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut parameters: Vec<String> = Vec::new();
        if !query.trim().is_empty() {
            parameters.push(format!("q={}", query_value(query)));
        }
        if let Some(sort) = sort {
            parameters.push(format!("sort={}", query_value(sort)));
        }
        if let Some(status) = status {
            parameters.push(format!("estado={}", query_value(status)));
        }
        parameters.push(format!("page={}", query_value(&page.to_string())));
        let url = format!("{API_URL}/series?{}", parameters.join("&"));
        let result: SeriesList = self.read(&url).await?;
        Ok(MangasPage {
            mangas: result
                .data
                .iter()
                .filter(|series| !series.slug.is_empty())
                .map(Series::to_manga)
                .collect(),
            has_next_page: result.has_next_page(),
        })
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() < 2 || *segments.first().ok_or(SourceError::NotFound)? != "comics" {
            return Ok(None);
        }
        let details: SeriesDetails = self
            .read(&format!(
                "{API_URL}/series/{}",
                *segments.get(1).ok_or(SourceError::NotFound)?
            ))
            .await?;
        Ok(Some(details.data.to_manga_details()))
    }
}

fn selected<T>(changes: &[FilterChange], position: i32, values: &[T], default: usize) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < values.len())
        .unwrap_or(default)
}

#[async_trait]
impl Source for LectorMangaLat {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 1,
            },
            Filter::Select {
                name: "Estado".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", Some("views"), None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", None, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = SORTS
            .get(selected(filters, 0, &SORTS, 1))
            .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
            .1;
        let status = STATUSES
            .get(selected(filters, 1, &STATUSES, 0))
            .ok_or_else(|| SourceError::Other("invalid STATUSES index".to_owned()))?
            .1;
        self.search(page, query, sort, status).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = memo_string(&manga.memo, "slug")?;
        let details: SeriesDetails = self.read(&format!("{API_URL}/series/{slug}")).await?;
        let series = details.data;
        Ok(MangaUpdate {
            manga: series.to_manga_details(),
            chapters: series
                .capitulos
                .iter()
                .map(|chapter| chapter.to_chapter(&series.slug))
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = match manga {
            Some(manga) => Some(format!(
                "{BASE_URL}/comics/{}",
                memo_string(&manga.memo, "slug")?
            )),
            None => None,
        };
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let series = memo_string(&chapter.memo, "series")?;
                let number = memo_string(&chapter.memo, "number")?;
                Ok(Some(format!(
                    "{BASE_URL}/comics/{series}/capitulo-{number}"
                )))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: ChapterPages = self
            .read(&format!("{API_URL}/capitulos/{}", chapter.url))
            .await?;
        Ok(pages
            .data
            .paginas
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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
    use serde_json::json;

    use super::*;

    #[test]
    fn chapter_numbers_keep_numbers_and_strings() {
        assert_eq!(primitive_content(&json!(75)), "75");
        assert_eq!(primitive_content(&json!(43.5)), "43.5");
        assert_eq!(primitive_content(&json!("12.5")), "12.5");
    }

    #[test]
    fn filter_defaults_match_the_original() {
        let changes: Vec<FilterChange> = Vec::new();
        assert_eq!(selected(&changes, 0, &SORTS, 1), 1);
        assert_eq!(selected(&changes, 1, &STATUSES, 0), 0);
    }

    #[test]
    fn descriptions_join_synopsis_alternative_titles_and_group() {
        let series = Series {
            id: 1,
            slug: "a".to_owned(),
            titulo: "A".to_owned(),
            titulo_alternativo: Some("B".to_owned()),
            sinopsis: Some("Sin".to_owned()),
            portada: None,
            tipo: None,
            estado: Some("Finalizado".to_owned()),
            generos: vec!["Drama".to_owned()],
            grupo: Some(Group {
                nombre: "G".to_owned(),
            }),
            capitulos: Vec::new(),
        };
        assert_eq!(
            series.description(),
            "Sin\n\nNombres alternativos: B\n\nGrupo: G"
        );
        let manga = series.to_manga_details();
        assert_eq!(manga.genre.as_deref(), Some("Drama"));
        assert_eq!(manga.status, COMPLETED);
    }
}
