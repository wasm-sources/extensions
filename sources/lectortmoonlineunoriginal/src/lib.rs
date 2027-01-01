#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    Filter, FilterChange, MangaUpdate, MangasPage, Page, SChapter, SManga, Source, SourceError,
    SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use std::sync::Arc;
use url::Url;
const BASE: &str = "https://lectortmo.online";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct LectorTmoOnlineUnoriginal {
    info: SourceInfo,
    net: Net,
    genres: tokio::sync::OnceCell<Vec<(String, String)>>,
}
const SORT: &[(&str, &str)] = &[
    ("Más Recientes", "date"),
    ("Más Populares", "views"),
    ("Mejor Valorados", "score"),
    ("Alfabético", "title"),
];
const TYPE: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
];
const STATUS: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("En Emisión", "En curso"),
    ("Completado", "Finalizado"),
    ("Hiatus", "Pausado"),
];
fn select(name: &str, options: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.into(),
        values: options.iter().map(|v| v.0.into()).collect(),
        default,
    }
}
fn field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}
fn manga(v: &Value) -> SManga {
    let status = field(v, "status").unwrap_or_default().to_lowercase();
    let mut genres = Vec::new();
    if let Some(t) = field(v, "type") {
        genres.push(t);
    }
    if let Some(g) = v.get("genres").and_then(Value::as_array) {
        genres.extend(g.iter().filter_map(|x| field(x, "name")));
    }
    SManga {
        url: field(v, "slug").unwrap_or_default(),
        title: field(v, "title"),
        thumbnail_url: field(v, "cover"),
        description: field(v, "synopsis"),
        author: field(v, "author"),
        artist: field(v, "artist"),
        genre: Some(genres.join(", ")),
        genres,
        original_language: v["type"]
            .as_str()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        status: if status.contains("curso") {
            1
        } else if status.contains("finalizado") {
            2
        } else if status.contains("pausado") {
            6
        } else if status.contains("cancelado") {
            5
        } else {
            0
        },
        ..SManga::default()
    }
}
fn chapter(v: &Value) -> SChapter {
    let number = field(v, "number").unwrap_or_default();
    SChapter {
        url: field(v, "slug").unwrap_or_default(),
        name: field(v, "title").unwrap_or_else(|| format!("Capítulo {number}")),
        number: number
            .parse::<f64>()
            .ok()
            .map(ext_common::metadata::chapter_number_string),
        chapter_number: number.parse().unwrap_or(-1.0),
        date_upload: field(v, "published_at")
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
            .map_or(0, |d| d.timestamp_millis()),
        ..SChapter::default()
    }
}
impl LectorTmoOnlineUnoriginal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let name = "LectorTmo.online (unoriginal)";
        Self {
            net,
            genres: tokio::sync::OnceCell::new(),
            info: SourceInfo {
                id: 5_421_672_499_331_648_652,
                name: name.into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{name} ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn json(&self, path: &str) -> Result<Value, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE}/api/{path}")))
            .await?
            .success()?;
        serde_json::from_slice(&response.body).map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let data = self.json("genres?lang=es").await?;
        let items = data
            .as_array()
            .ok_or_else(|| SourceError::Other("Invalid genre list".into()))?;
        let exclude = regex::Regex::new(
            r"(?i)\d{2,}|ads|admin|exoclick|acceso|olvidaste|option|reporte|uncategor|sin categor",
        )
        .map_err(|e| SourceError::Other(e.to_string()))?;
        let mut genres = vec![("Ver todo".into(), String::new())];
        for item in items {
            let (Some(name), Some(slug)) = (field(item, "name"), field(item, "slug")) else {
                continue;
            };
            if !slug.is_empty()
                && !slug.starts_with(char::is_numeric)
                && name.encode_utf16().count() <= 22
                && !exclude.is_match(&name)
            {
                genres.push((name, slug));
            }
        }
        Ok(genres)
    }
    async fn list(&self, page: i32, params: &[(&str, &str)]) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE}/api/mangas"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            for (k, v) in params {
                q.append_pair(k, v);
            }
            q.append_pair("lang", "es")
                .append_pair("per_page", "30")
                .append_pair("page", &page.to_string());
        }
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let v: Value = serde_json::from_slice(&response.body)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        Ok(MangasPage {
            mangas: v
                .pointer("/data")
                .unwrap_or(&serde_json::Value::Null)
                .as_array()
                .map_or_else(Vec::new, |a| a.iter().map(manga).collect()),
            has_next_page: v
                .pointer("/meta/current_page")
                .unwrap_or(&serde_json::Value::Null)
                .as_i64()
                < v.pointer("/meta/last_page")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_i64(),
        })
    }
}
#[async_trait]
impl Source for LectorTmoOnlineUnoriginal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out = vec![
            select("Orden", SORT, 1),
            select("Tipo", TYPE, 0),
            select("Estado", STATUS, 0),
        ];
        if let Some(genres) = self.genres.get() {
            out.insert(
                3,
                Filter::Select {
                    name: "Género".into(),
                    values: genres.iter().map(|(name, _)| name.clone()).collect(),
                    default: 0,
                },
            );
        } else {
            let _preload = self.genres.get_or_try_init(|| self.load_genres()).await;
            out.extend([
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: "Pulse 'Restablecer' para cargar los filtros".into(),
                },
            ]);
        }
        Ok(out)
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, &[("order", "views")]).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, &[("order", "date")]).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mut slug = None;
            if url.host_str() == Some("lectortmo.online") {
                let parts: Vec<_> = url
                    .path_segments()
                    .map_or_else(Vec::new, |p| p.filter(|s| !s.is_empty()).collect());
                match parts.as_slice() {
                    ["manga", value] => slug = Some((*value).to_owned()),
                    [value] => {
                        let response = self
                            .net
                            .send(Request::get(format!("{BASE}/api/chapters/{value}")))
                            .await?;
                        if (200..300).contains(&response.code) {
                            let data: Value = serde_json::from_slice(&response.body)
                                .map_err(|e| SourceError::Other(e.to_string()))?;
                            slug = field(
                                data.pointer("/data/manga")
                                    .unwrap_or(&serde_json::Value::Null),
                                "slug",
                            );
                        }
                    }
                    _ => {}
                }
            }
            let mangas = if let Some(slug) = slug {
                vec![manga(
                    self.json(&format!("mangas/{slug}"))
                        .await?
                        .get("data")
                        .ok_or(SourceError::NotFound)?,
                )]
            } else {
                Vec::new()
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let selected = |pos, options: &'static [(&'static str, &'static str)], default: usize| {
            let index = filters
                .iter()
                .find(|f| f.position == pos)
                .and_then(|f| f.select_state)
                .and_then(|i| usize::try_from(i).ok())
                .unwrap_or(default);
            options.get(index).map_or("", |v| v.1)
        };
        let mut params = Vec::new();
        if !query.trim().is_empty() {
            params.push(("q", query.trim()));
        }
        params.push(("order", selected(0, SORT, 1)));
        for (name, val) in [
            ("type", selected(1, TYPE, 0)),
            ("status", selected(2, STATUS, 0)),
        ] {
            if !val.is_empty() {
                params.push((name, val));
            }
        }
        if let Some(index) = filters
            .iter()
            .find(|f| f.position == 3)
            .and_then(|f| f.select_state)
            .and_then(|i| usize::try_from(i).ok())
            && index > 0
            && let Some((_, slug)) = self
                .genres
                .get_or_try_init(|| self.load_genres())
                .await?
                .get(index)
            && !slug.is_empty()
        {
            params.push(("genre", slug));
        }
        self.list(page, &params).await
    }
    async fn manga_update(
        &self,
        m: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let v = self.json(&format!("mangas/{}", m.url)).await?;
        let data = v.pointer("/data").unwrap_or(&serde_json::Value::Null);
        let mut m = manga(data);
        m.initialized = true;
        let chapters = data["chapters"]
            .as_array()
            .map_or_else(Vec::new, |a| a.iter().map(chapter).collect());
        Ok(MangaUpdate {
            manga: m,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let v = self.json(&format!("chapters/{}", c.url)).await?;
        Ok(v.pointer("/data/pages")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .map_or_else(Vec::new, |a| {
                a.iter()
                    .enumerate()
                    .map(|(i, v)| Page {
                        index: i32::try_from(i).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: v.as_str().map(str::to_owned),
                        music_key: None,
                    })
                    .collect()
            }))
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| format!("{BASE}/manga/{}", m.url)),
            c.iter()
                .map(|c| Some(format!("{BASE}/{}", c.url)))
                .collect(),
        ))
    }
    async fn set_preference(
        &self,
        _: usize,
        _: ext_common::api::PrefValue,
    ) -> Result<Vec<ext_common::api::Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<ext_common::api::Fetched, SourceError> {
        let f = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(f)
    }
}
#[test]
fn status_mapping() {
    assert_eq!(manga(&serde_json::json!({"status":"En curso"})).status, 1);
}

#[cfg(test)]
#[tokio::test]
async fn genres_appear_on_reset() {
    let tape = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../record/lectortmoonlineunoriginal/es/tape");
    let source = LectorTmoOnlineUnoriginal::new("es", Net::Tape(tape), Arc::new(|| 0));
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    let filters = source.filters().await.unwrap();
    assert!(
        matches!(filters.get(3).unwrap(), Filter::Select {name,values,..} if name=="Género" && values.len()>1)
    );
}
