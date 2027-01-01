#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::Deserialize;
use tokio::sync::OnceCell;
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwashot.lat";
const SOURCE_ID: i64 = 6_396_464_356_141_656_797;
const PREF_SHOW_LOCKED: &str = "pref_show_locked";

const TYPES: &[(&str, Option<&str>)] = &[
    ("Todos", None),
    ("+18", Some("adult")),
    ("BL", Some("bl")),
    ("Shoujo", Some("shoujo")),
    ("Manga", Some("manga")),
];

const STATUSES: &[(&str, Option<&str>)] = &[
    ("Cualquier estado", None),
    ("En emisión", Some("on-going")),
    ("Completado", Some("end")),
    ("En pausa", Some("on-hold")),
    ("Cancelado", Some("canceled")),
    ("Próximamente", Some("upcoming")),
];

#[derive(Deserialize)]
struct RankingDto {
    all: Vec<SimpleMangaDto>,
}

#[derive(Deserialize)]
struct SimpleMangaDto {
    slug: String,
    cover: String,
    title: String,
}

impl SimpleMangaDto {
    fn into_manga(self) -> SManga {
        SManga {
            url: format!("/manga/{}/", self.slug),
            title: Some(self.title),
            thumbnail_url: Some(self.cover),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct LibraryDto {
    n: i32,
    pages: i32,
    items: Vec<SimpleMangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDto {
    slug: String,
    cover: String,
    title: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    status: Option<String>,
    description: Option<String>,
    alt_titles: Option<String>,
}

#[derive(Deserialize)]
struct GenreDto {
    name: Option<String>,
}

#[derive(Deserialize)]
struct RatingDto {
    avg: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDetailsDto {
    m: MangaDto,
    chapters: Vec<f64>,
    ch_dates: HashMap<String, i64>,
    ch_levels: HashMap<String, String>,
    rating: RatingDto,
}

impl MangaDetailsDto {
    fn to_manga(&self) -> SManga {
        let mut genres = Vec::new();
        if let Some(kind) = &self.m.kind {
            genres.push(kind.clone());
        }
        for genre in &self.m.genres {
            if let Some(name) = &genre.name {
                genres.push(name.clone());
            }
        }
        let status = match self.m.status.as_deref() {
            Some("on-going") => 1,
            Some("end") => 2,
            Some("on-hold") => 6,
            Some("canceled") => 5,
            _ => 0,
        };
        let mut md = ext_common::markdown::MarkdownDescription::default();
        if self.rating.avg > 0.0 {
            let clamped = f64::from(self.rating.avg).clamp(0.0, 5.0);
            let mut stars = String::new();
            for i in 0..5u8 {
                let rem = clamped - f64::from(i);
                if rem >= 0.75 {
                    stars.push('★');
                } else if rem >= 0.25 {
                    stars.push('✬');
                } else {
                    stars.push('☆');
                }
            }
            let num = format!("{:.2}", self.rating.avg);
            let num = num.trim_end_matches('0').trim_end_matches('.');
            md.info(&format!("{stars} {num}"));
        }
        if let Some(desc) = &self.m.description {
            md.description_text(desc);
        }
        if let Some(alts) = &self.m.alt_titles {
            let list: Vec<String> = alts
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            if !list.is_empty() {
                md.alt_titles(&list, "Títulos alternativos");
            }
        }
        SManga {
            url: format!("/manga/{}/", self.m.slug),
            title: Some(self.m.title.clone()),
            thumbnail_url: Some(self.m.cover.clone()),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status,
            original_language: self
                .m
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self
                .m
                .alt_titles
                .iter()
                .flat_map(|s| s.split(','))
                .map(str::to_owned)
                .collect(),
            rating: ext_common::metadata::rating_from_scale(f64::from(self.rating.avg), 5.0, None),
            description: md.build(),
            initialized: true,
            ..SManga::default()
        }
    }

    fn chapters(&self, show_locked: bool) -> Vec<SChapter> {
        self.chapters
            .iter()
            .filter_map(|&num| {
                let raw = format!("{num}");
                let key = raw.strip_suffix(".0").unwrap_or(&raw);
                let level = self.ch_levels.get(key).map(String::as_str);
                if !show_locked && level.is_some() {
                    return None;
                }
                let name = match level {
                    Some("login") => format!("Capítulo {key} (Login)"),
                    Some("vip") => format!("Capítulo {key} (VIP)"),
                    Some("pago") => format!("Capítulo {key} (VIP de pago)"),
                    _ => format!("Capítulo {key}"),
                };
                let date_upload = self.ch_dates.get(key).copied().unwrap_or(0) * 1000;
                Some(SChapter {
                    url: format!("/manga/{}/capitulo-{key}/", self.m.slug),
                    name,
                    number: Some(ext_common::metadata::chapter_number_string(num)),
                    content_access: if matches!(level, Some("login" | "vip" | "pago")) {
                        ext_common::api::ContentAccess::Locked
                    } else {
                        ext_common::api::ContentAccess::Open
                    },
                    chapter_number: raw.parse().unwrap_or(-1.0),
                    date_upload,
                    ..SChapter::default()
                })
            })
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderDto {
    images: Vec<String>,
    pg_urls: Vec<String>,
    allowed: bool,
    pg_key: Option<String>,
}

impl ReaderDto {
    fn to_pages(&self) -> Vec<Page> {
        let use_pg = self.images.is_empty();
        let list = if use_pg { &self.pg_urls } else { &self.images };
        list.iter()
            .enumerate()
            .map(|(idx, url)| {
                let image_url = if use_pg {
                    match &self.pg_key {
                        Some(key) => format!("{url}#{key}"),
                        None => format!("{url}#null"),
                    }
                } else {
                    url.clone()
                };
                Page {
                    index: i32::try_from(idx).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect()
    }
}

fn extract_initial_data(html: &str) -> Result<String, SourceError> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("script#initial-data")
        .map_err(|err| SourceError::Other(format!("selector error: {err}")))?;
    doc.select(&sel)
        .next()
        .map(|el| el.text().collect())
        .ok_or_else(|| SourceError::Other("missing script#initial-data".to_owned()))
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let pair = std::str::from_utf8(bytes.get(i..i + 2)?).ok()?;
        out.push(u8::from_str_radix(pair, 16).ok()?);
        i += 2;
    }
    Some(out)
}

pub struct Manhwashot {
    info: SourceInfo,
    net: Net,
    show_locked: AtomicBool,
    genres: OnceCell<Vec<(String, String)>>,
}

impl Manhwashot {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "ManhwaShot".to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("ManhwaShot ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            show_locked: AtomicBool::new(false),
            genres: OnceCell::new(),
        }
    }

    async fn fetch_initial_data(&self, url: &str) -> Result<String, SourceError> {
        let resp = self.net.send(Request::get(url)).await?.success()?;
        extract_initial_data(&resp.text())
    }

    async fn get_manga_list(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut page_url = Url::parse(BASE_URL)
            .map_err(|err| SourceError::Other(format!("invalid base url: {err}")))?;
        {
            let mut segs = page_url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
            if let Some(parts) = url.path_segments() {
                for part in parts.take_while(|p| *p != "page").filter(|p| !p.is_empty()) {
                    segs.push(part);
                }
            }
            if page > 1 {
                segs.push("page");
                segs.push(&page.to_string());
            }
            segs.push("");
        }
        page_url.set_query(url.query().filter(|q| !q.is_empty()));
        let json = self.fetch_initial_data(page_url.as_str()).await?;
        let dto: LibraryDto = serde_json::from_str(&json)
            .map_err(|err| SourceError::Other(format!("library json: {err}")))?;
        Ok(MangasPage {
            mangas: dto
                .items
                .into_iter()
                .map(SimpleMangaDto::into_manga)
                .collect(),
            has_next_page: dto.n < dto.pages,
        })
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("Mostrar capítulos bloqueados".to_owned()),
            summary: Some(
                "Muestra con 🔒 los capítulos para usuarios registrados o VIP. Se abren tras iniciar sesión en WebView con una cuenta que pueda leerlos."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.show_locked.load(Ordering::Relaxed)),
            default: false,
        }]
    }
}

#[async_trait]
impl Source for Manhwashot {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let json = self
            .fetch_initial_data(&format!("{BASE_URL}/ranking/"))
            .await?;
        let dto: RankingDto = serde_json::from_str(&json)
            .map_err(|err| SourceError::Other(format!("ranking json: {err}")))?;
        Ok(MangasPage {
            mangas: dto
                .all
                .into_iter()
                .map(SimpleMangaDto::into_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/ultimas-actualizaciones/"))
            .map_err(|err| SourceError::Other(format!("invalid url: {err}")))?;
        self.get_manga_list(&url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut kind: Option<&str> = None;
        let mut status: Option<&str> = None;
        let mut genre_slugs: Vec<String> = Vec::new();
        let cached = self.genres.get();
        for change in filters {
            match change.position {
                0 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, val)) = TYPES.get(idx)
                    {
                        kind = *val;
                    }
                }
                1 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, val)) = STATUSES.get(idx)
                    {
                        status = *val;
                    }
                }
                2 => {
                    if let Some(group) = &change.group_change
                        && group.check_box_state == Some(true)
                        && let Some(idx) = usize::try_from(group.position).ok()
                        && let Some(genres) = cached
                        && let Some((_, slug)) = genres.get(idx)
                    {
                        genre_slugs.push(slug.clone());
                    }
                }
                _ => {}
            }
        }
        let mut url = Url::parse(&format!("{BASE_URL}/explorar/"))
            .map_err(|err| SourceError::Other(format!("invalid url: {err}")))?;
        if let Some(t) = kind {
            let mut segs = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid path".to_owned()))?;
            segs.pop_if_empty();
            segs.push(t);
        }
        let trimmed = query.trim();
        {
            let mut pairs = url.query_pairs_mut();
            if !trimmed.is_empty() {
                pairs.append_pair("q", trimmed);
            }
            if !genre_slugs.is_empty() {
                pairs.append_pair("genero", &genre_slugs.join(","));
            }
            if let Some(st) = status {
                pairs.append_pair("estado", st);
            }
            if kind.is_none() && trimmed.is_empty() && genre_slugs.is_empty() && status.is_none() {
                pairs.append_pair("ver", "todos");
            }
        }
        self.get_manga_list(&url, page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out = vec![
            Filter::Select {
                name: "Tipo".to_owned(),
                values: TYPES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Estado".to_owned(),
                values: STATUSES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
        ];
        match self.genres.get() {
            Some(list) if !list.is_empty() => {
                out.push(Filter::Group {
                    name: "Géneros".to_owned(),
                    filters: list
                        .iter()
                        .map(|(name, _)| Filter::CheckBox {
                            name: name.clone(),
                            default: false,
                        })
                        .collect(),
                });
            }
            None => {
                out.push(Filter::Separator {
                    name: String::new(),
                });
                out.push(Filter::Header {
                    name: "Pulse 'Restablecer' para cargar los filtros".to_owned(),
                });
            }
            _ => {}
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
        if position == 0
            && let PrefValue::Bool(flag) = value
        {
            self.show_locked.store(flag, Ordering::Relaxed);
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let json = self
            .fetch_initial_data(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let dto: MangaDetailsDto = serde_json::from_str(&json)
            .map_err(|err| SourceError::Other(format!("details json: {err}")))?;
        let show_locked = self.show_locked.load(Ordering::Relaxed);
        let updated_chapters = if fetch_chapters {
            dto.chapters(show_locked)
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: dto.to_manga(),
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| format!("{BASE_URL}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(format!("{BASE_URL}{}", ch.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let json = self
            .fetch_initial_data(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let reader: ReaderDto = serde_json::from_str(&json)
            .map_err(|err| SourceError::Other(format!("reader json: {err}")))?;
        if !reader.allowed {
            return Ok(Vec::new());
        }
        Ok(reader.to_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let raw_url = self.image_url(page).await?;
        let parsed = Url::parse(&raw_url).ok();
        let hex_key = parsed
            .as_ref()
            .and_then(|u| u.fragment())
            .filter(|f| !f.is_empty())
            .map(str::to_owned);
        let mut resp = self.net.send(Request::get(raw_url)).await?.success()?;
        if let Some(hex) = hex_key
            && resp.header("x-pg-enc") == Some("1")
            && let Some(key) = decode_hex(&hex)
            && !key.is_empty()
        {
            for (idx, byte) in resp.body.iter_mut().enumerate() {
                *byte ^= *key
                    .get(idx % key.len())
                    .ok_or_else(|| SourceError::Other("invalid key index".to_owned()))?;
            }
        }
        Ok(resp.into_fetched())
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
