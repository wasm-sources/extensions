pub mod crypto;
mod dto;
mod markdown;
mod nextjs;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ApiErrorDto, ChapterDto, GenreDto, MangaChaptersDto, MangaDto, MangaListDto, ScanFilterDto,
    parse_iso_instant,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PAGE_SIZE: i32 = 24;
const FILTER_HINT_ES: &str = "Pulse 'Restablecer' para cargar los filtros";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const QUALITY_PREF: &str = "image_quality";
const QUALITY_DEFAULT: &str = "hd";
const QUALITY_ENTRIES: &[&str] = &["Carga rápida", "Equilibrada", "Máxima calidad"];
const QUALITY_VALUES: &[&str] = &["sd", "hq", "hd"];

const SORTS: &[(&str, &str)] = &[
    ("Última actualización", "fecha_ultimo_capitulo"),
    ("Visitas", "n_visitas"),
    ("Fecha de creación", "date_created"),
    ("Nombre", "nombre"),
];

const STATUSES: &[(&str, Option<&str>)] = &[
    ("Todos", None),
    ("En emisión", Some("curso")),
    ("Hiatus", Some("pausado")),
    ("Terminado", Some("terminado")),
    ("Abandonado", Some("abandonado")),
];

const LETTERS: &[&str] = &[
    "Todas", "#", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P",
    "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
];

static BUNDLE_LINK_SEL: LazyLock<Selector> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "constant valid selector")]
    Selector::parse("link[rel=modulepreload][href*='/chapter-viewer-']").unwrap()
});

static VAULT_SEL: LazyLock<Selector> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "constant valid selector")]
    Selector::parse("#cw-reader-vault").unwrap()
});

struct SearchParams<'a> {
    page: i32,
    query: &'a str,
    sort: &'a str,
    status: Option<&'a str>,
    letter: Option<&'a str>,
    scan: Option<&'a str>,
    genres: &'a [String],
}

#[derive(Clone)]
struct FilterData {
    genres: Vec<GenreDto>,
    scans: Vec<ScanFilterDto>,
}

#[derive(Clone)]
struct PrefsState {
    base_url: String,
    quality: String,
}

pub struct Catharsis {
    config: Site,
    info: SourceInfo,
    net: Net,
    prefs: Mutex<PrefsState>,
    filter_data: Mutex<Option<FilterData>>,
}

impl Catharsis {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let is_configurable =
            config.custom_base_url || config.quirks.contains(&Quirk::ImageQualityPreference);
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        let prefs = PrefsState {
            base_url: config.base_url.clone(),
            quality: QUALITY_DEFAULT.to_owned(),
        };
        Self {
            config,
            info,
            net,
            prefs: Mutex::new(prefs),
            filter_data: Mutex::new(None),
        }
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn prefs_snapshot(&self) -> PrefsState {
        self.prefs.lock().map_or_else(
            |_| PrefsState {
                base_url: self.config.base_url.clone(),
                quality: QUALITY_DEFAULT.to_owned(),
            },
            |guard| guard.clone(),
        )
    }

    fn base_url(&self) -> String {
        self.prefs_snapshot().base_url
    }

    fn api_url(&self) -> String {
        format!("{}{}", self.base_url(), self.config.api_path)
    }

    fn get(&self, url: impl Into<String>) -> Request {
        Request::get(url).header("Referer", format!("{}/", self.base_url()))
    }

    fn api_get(&self, url: impl Into<String>) -> Request {
        let mut req = self.get(url);
        if self.has_quirk(Quirk::ApiAcceptHeader) {
            req = req.header("Accept", "application/json, text/plain, */*");
        }
        if self.has_quirk(Quirk::CatharsisWorldReader) {
            req = req.header("X-Catharsis-Web", "1");
        }
        req.header("System", &self.config.system_header)
            .header("X-FK-Sistema", &self.config.system_id)
    }

    fn manga_key(&self, dto: &MangaDto) -> String {
        if self.has_quirk(Quirk::MangaKeyId) {
            dto.id.to_string()
        } else {
            dto.slug.clone()
        }
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let key = if self.has_quirk(Quirk::NextJsSeriesDetails) {
            manga
                .memo
                .get("uuid")
                .and_then(Value::as_str)
                .unwrap_or(&manga.url)
        } else {
            &manga.url
        };
        format!("{}/{}/{key}", self.base_url(), self.config.manga_path)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        if self.has_quirk(Quirk::CatharsisWorldReader) {
            let mut parts = chapter.url.splitn(2, '/');
            let manga_id = parts.next().unwrap_or_default();
            let number = parts.next().unwrap_or_default();
            format!(
                "{}/{}/{manga_id}/chapter/{number}",
                self.base_url(),
                self.config.manga_path
            )
        } else if self.has_quirk(Quirk::NextJsSeriesDetails) {
            let (fallback_series, number) = chapter
                .url
                .rsplit_once('/')
                .unwrap_or((chapter.url.as_str(), ""));
            let series = chapter
                .memo
                .get("uuid")
                .and_then(Value::as_str)
                .unwrap_or(fallback_series);
            format!(
                "{}/{}/{series}/{number}",
                self.base_url(),
                self.config.manga_path
            )
        } else {
            format!(
                "{}/{}/{}",
                self.base_url(),
                self.config.manga_path,
                chapter.url
            )
        }
    }

    async fn series_uuid(&self, key: &str) -> Result<String, SourceError> {
        #[derive(serde::Deserialize)]
        struct SeriesList {
            data: Vec<SeriesIds>,
        }
        #[derive(serde::Deserialize)]
        struct SeriesIds {
            slug: String,
            uuid: String,
        }
        let mut url = Url::parse(&format!("{}/mangas", self.api_url()))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.query_pairs_mut().append_pair("name", key);
        let response = self
            .net
            .send(self.api_get(url.to_string()))
            .await?
            .success()?;
        let list: SeriesList = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse series uuid list: {error}")))?;
        Ok(list
            .data
            .into_iter()
            .find(|item| item.slug == key)
            .map_or_else(|| key.to_owned(), |item| item.uuid))
    }

    fn chapter_date(&self, chapter: &ChapterDto) -> i64 {
        let raw = if self.has_quirk(Quirk::DateCreatedOnly) {
            chapter.date_created.as_deref()
        } else {
            chapter
                .fecha_publicacion
                .as_deref()
                .or(chapter.date_created.as_deref())
        };
        parse_iso_instant(raw)
    }

    async fn search_mangas(&self, params: &SearchParams<'_>) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/mangas", self.api_url()))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &params.page.to_string());
            pairs.append_pair("limit", &PAGE_SIZE.to_string());
            let trimmed = params.query.trim();
            if !trimmed.is_empty() {
                pairs.append_pair("name", trimmed);
            }
            if !params.genres.is_empty() {
                pairs.append_pair("genre", &params.genres.join("|"));
            }
            if let Some(status) = params.status {
                pairs.append_pair("status", status);
            }
            if let Some(letter) = params.letter {
                pairs.append_pair("letter", letter);
            }
            if let Some(scan) = params.scan {
                pairs.append_pair("scan", scan);
            }
            pairs.append_pair("sort", params.sort);
        }
        let response = self
            .net
            .send(self.api_get(url.to_string()))
            .await?
            .success()?;
        let list: MangaListDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse manga list: {error}")))?;
        let base_url = self.base_url();
        let default_type = self.config.default_type.as_deref();
        let mangas = list
            .data
            .into_iter()
            .filter(|dto| !dto.is_novel())
            .map(|dto| {
                let key = self.manga_key(&dto);
                dto.to_smanga(key, &base_url, default_type)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: params.page < list.total_pages,
        })
    }

    async fn series_details(&self, key: &str) -> Result<Value, SourceError> {
        if self.has_quirk(Quirk::NextJsSeriesDetails) {
            let url = format!("{}/{}/{key}", self.base_url(), self.config.manga_path);
            let response = self.net.send(self.get(url)).await?.success()?;
            let html = response.text();
            return nextjs::extract_series_details(&html, key).ok_or_else(|| {
                SourceError::Other(
                    "No se encontraron los capítulos de la serie; actualiza la extensión"
                        .to_owned(),
                )
            });
        }
        let url = format!("{}/mangas/{key}", self.api_url());
        let response = self.net.send(self.api_get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse series details: {error}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some(self.config.manga_path.as_str()) {
            return Ok(None);
        }
        let Some(key) = segments.get(1).copied().filter(|key| !key.is_empty()) else {
            return Ok(None);
        };
        let details = self.series_details(key).await?;
        let dto: MangaDto = serde_json::from_value(details)
            .map_err(|error| SourceError::Other(format!("parse manga details: {error}")))?;
        let mut manga = dto.to_smanga(
            self.manga_key(&dto),
            &self.base_url(),
            self.config.default_type.as_deref(),
        );
        manga.initialized = true;
        Ok(Some(manga))
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_filter_data(&self) -> Result<FilterData, SourceError> {
        if let Some(cached) = self.cached_filter_data() {
            return Ok(cached);
        }
        let genres_resp = self
            .net
            .send(self.api_get(format!("{}/mangas/genres", self.api_url())))
            .await?
            .success()?;
        let scans_resp = self
            .net
            .send(self.api_get(format!("{}/mangas/scans", self.api_url())))
            .await?
            .success()?;
        let genres: Vec<GenreDto> = serde_json::from_slice(&genres_resp.body)
            .map_err(|error| SourceError::Other(format!("parse genres: {error}")))?;
        let scans: Vec<ScanFilterDto> = serde_json::from_slice(&scans_resp.body)
            .map_err(|error| SourceError::Other(format!("parse scans: {error}")))?;
        let data = FilterData { genres, scans };
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    fn base_filters() -> Vec<Filter> {
        vec![
            Filter::Sort {
                name: "Ordenar por".to_owned(),
                values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: Some(SortSelection {
                    index: 1,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Estado".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Letra".to_owned(),
                values: LETTERS.iter().map(|l| (*l).to_owned()).collect(),
                default: 0,
            },
        ]
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let prefs = self.prefs_snapshot();
        let mut out = Vec::new();
        if self.config.custom_base_url {
            out.push(Preference::EditTextPreference {
                key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
                title: Some("URL base personalizada".to_owned()),
                summary: Some(prefs.base_url.clone()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.base_url),
                default: Some(self.config.base_url.clone()),
                dialog_title: Some("URL base personalizada".to_owned()),
                dialog_message: Some("Dejar en blanco para usar la predeterminada".to_owned()),
                text: None,
            });
        }
        if self.has_quirk(Quirk::ImageQualityPreference) {
            out.push(Preference::ListPreference {
                key: Some(QUALITY_PREF.to_owned()),
                title: Some("Calidad de imagen".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.quality),
                default: Some(QUALITY_DEFAULT.to_owned()),
                entries: QUALITY_ENTRIES.iter().map(|s| (*s).to_owned()).collect(),
                entry_values: QUALITY_VALUES.iter().map(|s| (*s).to_owned()).collect(),
            });
        }
        out
    }

    fn check_site_error(response: &ext_common::Response) -> Result<(), SourceError> {
        if (200..300).contains(&response.code) {
            return Ok(());
        }
        let is_json = response.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("content-type") && v.starts_with("application/json")
        });
        let api_code = is_json
            .then(|| serde_json::from_slice::<ApiErrorDto>(&response.body).ok())
            .flatten()
            .and_then(|dto| dto.code);
        if let Some(msg) = site_message(api_code.as_deref()) {
            return Err(SourceError::Other(msg.to_owned()));
        }
        Err(SourceError::Http {
            code: response.code,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(self.get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn reader_changed() -> SourceError {
    SourceError::Io {
        host_unreachable: false,
    }
}

fn site_message(api_code: Option<&str>) -> Option<&'static str> {
    match api_code? {
        "CLIENT_NOT_ALLOWED" => Some("El sitio rechazó la conexión de la app; inténtalo más tarde"),
        "DATACENTER_BLOCKED" => Some("Desactiva la VPN o el proxy para leer en este sitio"),
        "EARLY_ACCESS" => {
            Some("Este capítulo aún está en acceso anticipado en el sitio; vuelve más tarde")
        }
        "LOGIN_REQUIRED" => Some("Inicia sesión en WebView para leer este capítulo"),
        _ => None,
    }
}

fn http_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[derive(Debug, PartialEq, Eq)]
enum BaseUrlEdit {
    Default,
    Set(String),
    Invalid,
}

fn base_url_edit(raw: &str) -> BaseUrlEdit {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return BaseUrlEdit::Default;
    }
    let Ok(url) = Url::parse(trimmed) else {
        return BaseUrlEdit::Invalid;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return BaseUrlEdit::Invalid;
    }
    let Some(host) = url.host_str() else {
        return BaseUrlEdit::Invalid;
    };
    BaseUrlEdit::Set(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

fn parse_sort(filters: &[FilterChange]) -> String {
    let selection = filters
        .iter()
        .find(|c| c.position == 0)
        .and_then(|c| c.sort_state)
        .unwrap_or(SortSelection {
            index: 1,
            ascending: false,
        });
    let idx = usize::try_from(selection.index).unwrap_or(1);
    let field = SORTS.get(idx).map_or("n_visitas", |(_, field)| *field);
    if selection.ascending {
        field.to_owned()
    } else {
        format!("-{field}")
    }
}

fn select_index(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|c| c.position == position)
        .and_then(|c| c.select_state)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0)
}

fn extract_bundle_url(html: &str, response_url: &str) -> Result<Option<Url>, SourceError> {
    let doc = Html::parse_document(html);
    let base = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
    let bundle_href = doc
        .select(&BUNDLE_LINK_SEL)
        .next()
        .and_then(|el| el.attr("href"))
        .and_then(|href| base.join(href).ok());
    let has_seed = doc
        .select(&VAULT_SEL)
        .next()
        .and_then(|el| el.attr("data-cw-seed"))
        .is_some_and(|s| !s.is_empty());
    Ok(bundle_href.filter(|_| has_seed))
}

#[async_trait]
impl Source for Catharsis {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_mangas(&SearchParams {
            page,
            query: "",
            sort: "-n_visitas",
            status: None,
            letter: None,
            scan: None,
            genres: &[],
        })
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_mangas(&SearchParams {
            page,
            query: "",
            sort: "-fecha_ultimo_capitulo",
            status: None,
            letter: None,
            scan: None,
            genres: &[],
        })
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let sort = parse_sort(filters);
        let status = STATUSES
            .get(select_index(filters, 1))
            .and_then(|(_, val)| *val);
        let letter_idx = select_index(filters, 2);
        let letter = (letter_idx > 0)
            .then(|| LETTERS.get(letter_idx).copied())
            .flatten();

        let mut scan = None;
        let mut genres = Vec::new();
        if let Some(data) = self.cached_filter_data() {
            let has_scans = !data.scans.is_empty();
            if has_scans {
                let idx = select_index(filters, 3);
                if idx > 0
                    && let Some(entry) = data.scans.get(idx - 1)
                {
                    scan = Some(entry.id.to_string());
                }
            }
            if !data.genres.is_empty() {
                let genre_pos = if has_scans { 4 } else { 3 };
                for change in filters.iter().filter(|c| c.position == genre_pos) {
                    if let Some(child) = change.group_change.as_deref()
                        && child.check_box_state == Some(true)
                        && let Ok(pos) = usize::try_from(child.position)
                        && let Some(genre) = data.genres.get(pos)
                    {
                        genres.push(genre.id.clone());
                    }
                }
            }
        }
        self.search_mangas(&SearchParams {
            page,
            query,
            sort: &sort,
            status,
            letter,
            scan: scan.as_deref(),
            genres: &genres,
        })
        .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out = Self::base_filters();
        let Some(data) = self.cached_filter_data() else {
            let _preload = self.load_filter_data().await;
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: FILTER_HINT_ES.to_owned(),
            });
            return Ok(out);
        };
        if !data.scans.is_empty() {
            let mut values = vec!["Todos".to_owned()];
            values.extend(data.scans.into_iter().map(|s| s.nombre));
            out.push(Filter::Select {
                name: "Grupo".to_owned(),
                values,
                default: 0,
            });
        }
        if !data.genres.is_empty() {
            let filters = data
                .genres
                .into_iter()
                .map(|g| Filter::CheckBox {
                    name: g.nombre,
                    default: false,
                })
                .collect();
            out.push(Filter::Group {
                name: "Géneros".to_owned(),
                filters,
            });
        }
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            let mut idx = 0;
            if self.config.custom_base_url {
                if position == idx
                    && let PrefValue::Text(raw) = &value
                {
                    match base_url_edit(raw) {
                        BaseUrlEdit::Default => prefs.base_url.clone_from(&self.config.base_url),
                        BaseUrlEdit::Set(url) => prefs.base_url = url,
                        BaseUrlEdit::Invalid => {}
                    }
                }
                idx += 1;
            }
            if self.has_quirk(Quirk::ImageQualityPreference)
                && position == idx
                && let PrefValue::Text(raw) = &value
                && QUALITY_VALUES.contains(&raw.as_str())
            {
                prefs.quality.clone_from(raw);
            }
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let aedex_uuid = if self.has_quirk(Quirk::NextJsSeriesDetails) {
            if let Some(uuid) = manga.memo.get("uuid").and_then(Value::as_str) {
                Some(uuid.to_owned())
            } else {
                Some(self.series_uuid(&manga.url).await?)
            }
        } else {
            None
        };
        let lookup_key = aedex_uuid.as_deref().unwrap_or(&manga.url);
        let details = self.series_details(lookup_key).await?;
        let dto: MangaDto = serde_json::from_value(details.clone())
            .map_err(|error| SourceError::Other(format!("parse manga details: {error}")))?;
        let chapters_dto: MangaChaptersDto = serde_json::from_value(details)
            .map_err(|error| SourceError::Other(format!("parse manga chapters: {error}")))?;
        let key = self.manga_key(&dto);
        let base_url = self.base_url();
        let mut smanga = dto.to_smanga(key.clone(), &base_url, self.config.default_type.as_deref());
        smanga.initialized = true;
        let scanlator = dto.scanlator();

        let mut published: Vec<ChapterDto> = chapters_dto
            .capitulos
            .into_iter()
            .filter(|ch| ch.estado.is_none() || ch.estado.as_deref() == Some("publicado"))
            .collect();
        published.sort_by(|a, b| {
            b.temporada
                .cmp(&a.temporada)
                .then_with(|| b.numero.total_cmp(&a.numero))
        });
        let mut chapters: Vec<SChapter> = published
            .iter()
            .map(|ch| ch.to_schapter(&key, scanlator.clone(), self.chapter_date(ch)))
            .collect();
        if let Some(uuid) = aedex_uuid {
            smanga.url.clone_from(&manga.url);
            smanga
                .memo
                .insert("uuid".to_owned(), Value::String(uuid.clone()));
            for chapter in &mut chapters {
                let number = chapter
                    .url
                    .rsplit_once('/')
                    .map_or(chapter.url.as_str(), |(_, n)| n);
                chapter.url = format!("{}/{number}", manga.url);
                chapter
                    .memo
                    .insert("uuid".to_owned(), Value::String(uuid.clone()));
            }
        }
        Ok(MangaUpdate {
            manga: smanga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters.iter().map(|c| Some(self.chapter_url(c))).collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if self.has_quirk(Quirk::CatharsisWorldReader) {
            let chapter_page = self.chapter_url(chapter);
            let response = self.net.send(self.get(&chapter_page)).await?;
            Self::check_site_error(&response)?;
            let Some(bundle_url) = extract_bundle_url(&response.text(), &response.url)? else {
                return Err(reader_changed());
            };
            let _ = self.net.send(self.get(bundle_url.to_string())).await?;
            return Err(reader_changed());
        }
        Err(SourceError::Unsupported)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn chapter_urls_match_both_sites() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let cw = Catharsis::new(
            sites::site("catharsisworld").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        let aedex = Catharsis::new(sites::site("aedex").unwrap(), net, clock);
        let cw_chapter = SChapter {
            url: "83/130".to_owned(),
            ..SChapter::default()
        };
        let aedex_chapter = SChapter {
            url: "my-series/12".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            cw.chapter_url(&cw_chapter),
            "https://newcatharsis.dig-it.info/manga/83/chapter/130"
        );
        assert_eq!(
            aedex.chapter_url(&aedex_chapter),
            "https://aedexnox.com/comic/my-series/12"
        );
    }

    #[test]
    fn base_url_edits_keep_only_scheme_host_and_port() {
        assert_eq!(
            base_url_edit("https://mirror.example/some/path?q=1"),
            BaseUrlEdit::Set("https://mirror.example".to_owned())
        );
        assert_eq!(
            base_url_edit(" http://mirror.example:8080/ "),
            BaseUrlEdit::Set("http://mirror.example:8080".to_owned())
        );
        assert_eq!(
            base_url_edit("https://mirror.example:443"),
            BaseUrlEdit::Set("https://mirror.example".to_owned())
        );
        assert_eq!(base_url_edit(""), BaseUrlEdit::Default);
        assert_eq!(base_url_edit("   "), BaseUrlEdit::Default);
        assert_eq!(base_url_edit("mirror.example"), BaseUrlEdit::Invalid);
        assert_eq!(base_url_edit("ftp://mirror.example"), BaseUrlEdit::Invalid);
    }

    #[test]
    fn http_url_accepts_url_queries_only() {
        assert!(http_url("https://newcatharsis.dig-it.info/manga/83").is_some());
        assert!(http_url("love").is_none());
        assert!(http_url("ftp://newcatharsis.dig-it.info/manga/83").is_none());
    }

    fn recorded_net(stem: &str) -> Net {
        Net::Tape(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../record")
                .join(stem)
                .join("es")
                .join("tape"),
        )
    }

    #[tokio::test]
    async fn url_search_loads_the_series_page() -> Result<(), SourceError> {
        let clock: Clock = Arc::new(|| 0);
        let cw = Catharsis::new(
            sites::site("catharsisworld").unwrap(),
            recorded_net("catharsisworld"),
            Arc::clone(&clock),
        );
        let page = cw
            .search(1, "https://newcatharsis.dig-it.info/manga/83", &[])
            .await?;
        assert!(!page.has_next_page);
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "83"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Lágrimas entre Flores Marchitas")
        );
        assert!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .initialized
        );

        let elsewhere = cw.search(1, "https://example.org/manga/83", &[]).await?;
        assert!(elsewhere.mangas.is_empty() && !elsewhere.has_next_page);
        let not_a_series = cw
            .search(1, "https://newcatharsis.dig-it.info/assets/83", &[])
            .await?;
        assert!(not_a_series.mangas.is_empty() && !not_a_series.has_next_page);
        Ok(())
    }

    #[tokio::test]
    async fn set_preference_keeps_the_previous_base_url_when_invalid() -> Result<(), SourceError> {
        let clock: Clock = Arc::new(|| 0);
        let cw = Catharsis::new(
            sites::site("catharsisworld").unwrap(),
            Net::Tape("unused".into()),
            clock,
        );
        let updated = cw
            .set_preference(0, PrefValue::Text("not a url".to_owned()))
            .await?;
        assert!(matches!(
            updated.first().expect("expected test fixture entry"),
            Preference::EditTextPreference { current_value: Some(v), .. }
                if v == "https://newcatharsis.dig-it.info"
        ));
        let updated = cw.set_preference(0, PrefValue::Text(String::new())).await?;
        assert!(matches!(
            updated.first().expect("expected test fixture entry"),
            Preference::EditTextPreference { current_value: Some(v), .. }
                if v == "https://newcatharsis.dig-it.info"
        ));
        Ok(())
    }

    #[tokio::test]
    async fn set_preference_updates_base_url_and_quality() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let cw = Catharsis::new(sites::site("catharsisworld").unwrap(), net, clock);
        let updated = cw
            .set_preference(0, PrefValue::Text("https://mirror.example/".to_owned()))
            .await?;
        assert!(matches!(
            updated.first().expect("expected test fixture entry"),
            Preference::EditTextPreference { current_value: Some(v), .. } if v == "https://mirror.example"
        ));
        let updated = cw
            .set_preference(1, PrefValue::Text("sd".to_owned()))
            .await?;
        assert!(matches!(
            updated.get(1).expect("expected test fixture entry"),
            Preference::ListPreference { current_value: Some(v), .. } if v == "sd"
        ));
        Ok(())
    }
}
