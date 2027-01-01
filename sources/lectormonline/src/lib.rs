#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://lectorfenix.com";
const SOURCE_ID: i64 = 4_234_224_579_308_349_686;
const IMG3_HOSTS: &[&str] = &["image3", "img", "media"];
const SORTS: &[(&str, &str)] = &[
    ("Capítulos recientes", "recent_chapter"),
    ("Más populares", "views"),
    ("Más nuevos", "created_at"),
];

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Deserialize)]
struct SvelteDataDto {
    location: Option<String>,
    nodes: Option<Vec<SvelteNodeDto>>,
}

#[derive(Deserialize)]
struct SvelteNodeDto {
    #[serde(rename = "type")]
    kind: String,
    data: Option<Vec<Value>>,
    error: Option<SvelteErrorDto>,
}

#[derive(Deserialize)]
struct SvelteErrorDto {
    message: String,
}

#[derive(Deserialize)]
struct ComicsPageDto {
    results: ComicsResultDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicsResultDto {
    comics: Vec<ComicCardDto>,
    page: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicCardDto {
    name: String,
    url_path: String,
    cover_image: Option<String>,
}

#[derive(Deserialize)]
struct ComicPageDto {
    comic: ComicDto,
    #[serde(default)]
    recommendations: Vec<RecommendationDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicDto {
    title: String,
    title_alternative: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    cover_image: Option<String>,
    status: Option<String>,
    comic_path: String,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    comic_scans: Vec<ComicScanDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecommendationDto {
    title: String,
    comic_path: String,
    cover_image: Option<String>,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicScanDto {
    scan_group: ScanGroupDto,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ScanGroupDto {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: i64,
    chapter_number: f64,
    release_date: Option<String>,
}

#[derive(Deserialize)]
struct ChapterPageDto {
    chapter: Option<ReaderChapterDto>,
}

#[derive(Deserialize)]
struct ReaderChapterDto {
    #[serde(default)]
    url_pages: Vec<String>,
}

fn reader_image_url(raw: &str, base_url: &str) -> Result<String, SourceError> {
    let site = Url::parse(base_url).map_err(|e| SourceError::Other(e.to_string()))?;
    let image = site
        .join(raw)
        .map_err(|e| SourceError::Other(e.to_string()))?;
    let host = image.host_str().unwrap_or_default();
    let site_host = site.host_str().unwrap_or_default();
    if host.ends_with(".1ikvisim.site") {
        return Ok(ikigai_proxy(&site, image.as_str()));
    }
    if host.ends_with(".ikigaimangas.cloud") {
        let sub = host.split('.').next().unwrap_or_default();
        let is_img3 = image.path().starts_with("/series/")
            || image.path().starts_with("/posts/")
            || IMG3_HOSTS.contains(&sub);
        let mirror = if is_img3 {
            "img3.1ikvisim.site"
        } else {
            "img2.1ikvisim.site"
        };
        let rewritten = with_host(&image, mirror)?;
        return Ok(ikigai_proxy(&site, rewritten.as_str()));
    }
    if host == "media.imagesolymp.xyz" {
        return Ok(with_host(&image, "img.imolbl1.site")?.into());
    }
    if host == format!("api.{site_host}") && image.path().starts_with("/covers/") {
        return Ok(with_host(&image, site_host)?.into());
    }
    Ok(image.into())
}

fn with_host(url: &Url, host: &str) -> Result<Url, SourceError> {
    let mut out = url.clone();
    out.set_scheme("https")
        .map_err(|()| SourceError::Other("failed to set https scheme".to_owned()))?;
    out.set_host(Some(host))
        .map_err(|e| SourceError::Other(e.to_string()))?;
    Ok(out)
}

fn ikigai_proxy(site: &Url, image_url: &str) -> String {
    let mut out = site.clone();
    out.set_path("/api/img/ikigai.webp");
    out.set_query(None);
    out.query_pairs_mut().append_pair("url", image_url);
    out.into()
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn format_chapter_number(n: f64) -> String {
    let raw = n.to_string();
    raw.strip_suffix(".0").unwrap_or(&raw).to_owned()
}

fn resolve_devalue(data: &[Value], element: &Value) -> Result<Value, SourceError> {
    match element {
        Value::Array(items) => {
            if items.first().and_then(Value::as_str) == Some("Date")
                && let Some(iso) = items.get(1)
            {
                return Ok(iso.clone());
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(deref_devalue(data, item)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), deref_devalue(data, v)?);
            }
            Ok(Value::Object(out))
        }
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            Ok(other.clone())
        }
    }
}

fn deref_devalue(data: &[Value], reference: &Value) -> Result<Value, SourceError> {
    let idx = reference
        .as_i64()
        .ok_or_else(|| SourceError::Other("invalid sveltekit devalue index".to_owned()))?;
    if idx < 0 {
        return Ok(Value::Null);
    }
    let pos = usize::try_from(idx)
        .map_err(|_error| SourceError::Other("sveltekit devalue index overflow".to_owned()))?;
    let target = data.get(pos).ok_or_else(|| {
        SourceError::Other(format!("sveltekit devalue index {pos} out of bounds"))
    })?;
    resolve_devalue(data, target)
}

fn data_url(page_url: &Url) -> Url {
    let mut out = page_url.clone();
    let trimmed = out.path().trim_end_matches('/');
    out.set_path(&format!("{trimmed}/__data.json"));
    out.query_pairs_mut()
        .append_pair("x-sveltekit-invalidated", "01");
    out
}

impl ComicCardDto {
    fn to_smanga(&self) -> Result<SManga, SourceError> {
        let thumbnail_url = self
            .cover_image
            .as_deref()
            .map(|c| reader_image_url(c, BASE))
            .transpose()?;
        Ok(SManga {
            url: self.url_path.clone(),
            title: Some(self.name.clone()),
            thumbnail_url,
            ..SManga::default()
        })
    }
}

impl RecommendationDto {
    fn to_smanga(&self) -> Result<SManga, SourceError> {
        let thumbnail_url = self
            .cover_image
            .as_deref()
            .map(|c| reader_image_url(c, BASE))
            .transpose()?;
        Ok(SManga {
            url: self.comic_path.clone(),
            title: Some(self.title.clone()),
            thumbnail_url,
            ..SManga::default()
        })
    }
}

impl ComicDto {
    fn to_smanga(&self) -> Result<SManga, SourceError> {
        let thumbnail_url = self
            .cover_image
            .as_deref()
            .map(|c| reader_image_url(c, BASE))
            .transpose()?;
        let mut md = MarkdownDescription::default();
        if let Some(desc) = self.description.as_deref() {
            md.description_text(desc);
        }
        let kind_genre = match self.kind.as_str() {
            "manhwa" => "Manhwa",
            "manhua" => "Manhua",
            _ => "Manga",
        };
        let mut genres = vec![kind_genre.to_owned()];
        genres.extend(self.genres.iter().map(|g| g.name.clone()));
        let status = match self.status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("cancelled") => 5,
            _ => 0,
        };
        Ok(SManga {
            url: self.comic_path.clone(),
            title: Some(self.title.clone()),
            thumbnail_url,
            author: self.author.clone(),
            artist: self.artist.clone(),
            description: md.build(),
            genres: genres.clone(),
            alt_titles: self.title_alternative.iter().cloned().collect(),
            genre: Some(genres.join(", ")),
            status,
            initialized: true,
            ..SManga::default()
        })
    }

    fn to_chapters(&self) -> Vec<SChapter> {
        let mut chapters: Vec<_> = self
            .comic_scans
            .iter()
            .flat_map(|scan| scan.chapters.iter().map(move |ch| (scan, ch)))
            .collect();
        chapters.sort_by(|(_, a), (_, b)| b.chapter_number.total_cmp(&a.chapter_number));
        chapters
            .into_iter()
            .map(|(scan, ch)| SChapter {
                url: format!("{}/chapters/{}", self.comic_path, ch.id),
                name: format!("Capítulo {}", format_chapter_number(ch.chapter_number)),
                number: Some(ext_common::metadata::chapter_number_string(
                    ch.chapter_number,
                )),
                chapter_number: ch.chapter_number.to_string().parse().unwrap_or(-1.0),
                scanlators: vec![scan.scan_group.name.clone()],
                scanlator: Some(scan.scan_group.name.clone()),
                date_upload: parse_instant(ch.release_date.as_deref()),
                ..SChapter::default()
            })
            .collect()
    }
}

pub struct MangoLibreria {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
}

impl MangoLibreria {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            genres: Mutex::new(None),
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangoLibreria".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangoLibreria ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
        }
    }

    async fn get_data(&self, mut url: Url) -> Result<Value, SourceError> {
        let site = Url::parse(BASE).map_err(|e| SourceError::Other(e.to_string()))?;
        for _ in 0..5 {
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let dto: SvelteDataDto = serde_json::from_slice(&response.body)
                .map_err(|e| SourceError::Other(e.to_string()))?;
            if let Some(location) = dto.location {
                let resolved = site
                    .join(&location)
                    .map_err(|e| SourceError::Other(e.to_string()))?;
                url = data_url(&resolved);
                continue;
            }
            let nodes = dto
                .nodes
                .ok_or_else(|| SourceError::Other("missing sveltekit nodes".to_owned()))?;
            let node = nodes
                .into_iter()
                .rev()
                .find(|n| n.kind == "data" || n.kind == "error")
                .ok_or_else(|| SourceError::Other("missing sveltekit data node".to_owned()))?;
            let Some(data) = node.data else {
                let msg = node
                    .error
                    .map_or_else(|| "unknown sveltekit error".to_owned(), |e| e.message);
                return Err(SourceError::Other(msg));
            };
            let root = data
                .first()
                .ok_or_else(|| SourceError::Other("empty sveltekit data array".to_owned()))?;
            return resolve_devalue(&data, root);
        }
        Err(SourceError::Other(
            "too many sveltekit redirects".to_owned(),
        ))
    }

    async fn search_with(
        &self,
        page: i32,
        query: &str,
        sort_idx: usize,
        is_desc: bool,
        genres: &[String],
    ) -> Result<MangasPage, SourceError> {
        let comics_url =
            Url::parse(&format!("{BASE}/comics")).map_err(|e| SourceError::Other(e.to_string()))?;
        let mut url = data_url(&comics_url);
        let sort_val = SORTS.get(sort_idx).map_or("views", |(_, v)| *v);
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("page", &page.to_string());
            qp.append_pair("limit", "30");
            qp.append_pair("sort", sort_val);
            if !is_desc {
                qp.append_pair("isDesc", "false");
            }
            if !query.is_empty() {
                qp.append_pair("q", query);
            }
            if !genres.is_empty() {
                qp.append_pair("genres", &genres.join(","));
            }
        }
        let value = self.get_data(url).await?;
        let dto: ComicsPageDto =
            serde_json::from_value(value).map_err(|e| SourceError::Other(e.to_string()))?;
        let mangas = dto
            .results
            .comics
            .iter()
            .map(ComicCardDto::to_smanga)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: dto.results.page < dto.results.total_pages,
        })
    }
}

#[async_trait]
impl Source for MangoLibreria {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out = vec![Filter::Sort {
            name: "Ordenar por".to_owned(),
            values: SORTS.iter().map(|(n, _)| (*n).to_owned()).collect(),
            default: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
        }];
        if let Ok(guard) = self.genres.lock()
            && let Some(list) = guard.as_ref()
            && !list.is_empty()
        {
            out.push(Filter::Group {
                name: "Géneros".to_owned(),
                filters: list
                    .iter()
                    .map(|g| Filter::CheckBox {
                        name: g.clone(),
                        default: false,
                    })
                    .collect(),
            });
        } else {
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Pulse 'Restablecer' para cargar los filtros".to_owned(),
            });
        }
        Ok(out)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with(page, "", 1, true, &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with(page, "", 0, true, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort_idx = 1usize;
        let mut is_desc = true;
        let mut checked = Vec::new();
        for f in filters {
            if f.position == 0
                && let Some(sort) = f.sort_state
            {
                sort_idx = usize::try_from(sort.index).unwrap_or(1);
                is_desc = !sort.ascending;
            }
            if f.position == 1
                && let Some(ch) = f.group_change.as_deref()
                && ch.check_box_state == Some(true)
                && let Ok(idx) = usize::try_from(ch.position)
            {
                checked.push(idx);
            }
        }
        let mut selected_genres = Vec::new();
        if let Ok(guard) = self.genres.lock()
            && let Some(list) = guard.as_ref()
        {
            for idx in checked {
                if let Some(g) = list.get(idx) {
                    selected_genres.push(g.clone());
                }
            }
        }
        self.search_with(page, query, sort_idx, is_desc, &selected_genres)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let page_url = Url::parse(&format!("{BASE}{}", manga.url))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let value = self.get_data(data_url(&page_url)).await?;
        let dto: ComicPageDto =
            serde_json::from_value(value).map_err(|e| SourceError::Other(e.to_string()))?;
        let related = dto
            .recommendations
            .iter()
            .map(RecommendationDto::to_smanga)
            .collect::<Result<Vec<_>, _>>()?;
        let chapters = dto.comic.to_chapters();
        let updated = dto.comic.to_smanga()?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: (!related.is_empty()).then_some(related),
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let page_url = Url::parse(&format!("{BASE}{}", chapter.url))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let value = self.get_data(data_url(&page_url)).await?;
        let dto: ChapterPageDto =
            serde_json::from_value(value).map_err(|e| SourceError::Other(e.to_string()))?;
        let reader = dto.chapter.ok_or_else(|| {
            SourceError::Other("Capítulo no encontrado, actualiza la lista de capítulos".to_owned())
        })?;
        reader
            .url_pages
            .iter()
            .enumerate()
            .map(|(index, raw)| {
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(reader_image_url(raw, BASE)?),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self
            .net
            .send(Request::get(self.image_url(page).await?))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
