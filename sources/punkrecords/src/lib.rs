#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use std::sync::Arc;
use url::Url;
const BASE: &str = "https://punkrecordz.com";
pub struct PunkRecords {
    info: SourceInfo,
    net: Net,
}
fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(str::to_owned)
}
fn date(v: &Value, key: &str) -> i64 {
    v.get(key)
        .and_then(Value::as_str)
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |d| d.timestamp_millis())
}
fn manga(v: &Value, detail: bool) -> SManga {
    let mut genres = Vec::new();
    for key in ["genres", "tags"] {
        if let Some(a) = v[key].as_array() {
            for g in a.iter().filter_map(Value::as_str) {
                if !genres.contains(&g) {
                    genres.push(g);
                }
            }
        }
    }
    let mut description = string(v, "description");
    if let Some(alt) = string(v, "altTitle") {
        let items = alt
            .split(", ")
            .map(|s| format!("- {s}"))
            .collect::<Vec<_>>()
            .join("\n");
        if !items.is_empty() {
            let d = description.get_or_insert_with(String::new);
            if !d.is_empty() {
                d.push_str("\n\n");
            }
            d.push_str("**Alternative Names:**\n");
            d.push_str(&items);
        }
    }
    SManga {
        url: format!("/{}", v["slug"].as_str().unwrap_or_default()),
        title: string(v, "title"),
        thumbnail_url: string(v, "coverFullUrl")
            .filter(|_| detail)
            .or_else(|| string(v, "coverUrl").map(|s| format!("{BASE}{s}"))),
        author: detail.then(|| string(v, "author")).flatten(),
        artist: detail.then(|| string(v, "artist")).flatten(),
        description: detail.then_some(description).flatten(),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        initialized: detail,
        ..SManga::default()
    }
}
impl PunkRecords {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let name = "Punk Records";
        Self {
            net,
            info: SourceInfo {
                id: 4_646_674_279_369_583_651,
                name: name.into(),
                lang: lang.into(),
                display_name: format!("{name} ({})", lang.to_uppercase()),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn get(&self, url: &str) -> Result<Value, SourceError> {
        let r = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&r.body).map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn list(
        &self,
        path: &str,
        page: i32,
        key: &str,
        value: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut u = Url::parse(&format!("{BASE}/api/{path}"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        u.query_pairs_mut()
            .append_pair(key, value)
            .append_pair("page", &page.to_string())
            .append_pair("perPage", "24");
        let v = self.get(u.as_str()).await?;
        Ok(MangasPage {
            mangas: v
                .pointer("/items")
                .unwrap_or(&serde_json::Value::Null)
                .as_array()
                .map_or_else(Vec::new, |a| a.iter().map(|v| manga(v, false)).collect()),
            has_next_page: v
                .pointer("/page")
                .unwrap_or(&serde_json::Value::Null)
                .as_i64()
                .unwrap_or_default()
                < v.pointer("/totalPages")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_i64()
                    .unwrap_or_default(),
        })
    }
}
#[async_trait]
impl Source for PunkRecords {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("mangas", page, "sort", "popular").await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("mangas", page, "sort", "updated").await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        _: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let parts: Vec<_> = url
                .path_segments()
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect();
            let slug = if url.host_str() == Some("punkrecordz.com")
                && parts.len() >= 2
                && *parts.first().ok_or(SourceError::NotFound)? == "manga"
            {
                Some(format!("/{}", *parts.get(1).ok_or(SourceError::NotFound)?))
            } else {
                None
            };
            let mangas = if let Some(slug) = slug {
                vec![
                    self.manga_update(
                        SManga {
                            url: slug,
                            ..SManga::default()
                        },
                        vec![],
                        true,
                        false,
                    )
                    .await?
                    .manga,
                ]
            } else {
                vec![]
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.list("search", page, "q", query.trim()).await
    }
    async fn manga_update(
        &self,
        _m: SManga,
        _c: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let v = self
            .get(&format!(
                "{BASE}/api/mangas/{}",
                _m.url.trim_start_matches('/')
            ))
            .await?;
        let m = manga(
            v.pointer("/manga").unwrap_or(&serde_json::Value::Null),
            true,
        );
        let chapters = v
            .pointer("/chapters")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .map_or_else(Vec::new, |a| {
                a.iter()
                    .rev()
                    .map(|c| {
                        let n = c["number"].as_f64().unwrap_or_default();
                        let default = format!("Chapitre {n}");
                        let name = string(c, "title")
                            .filter(|s| s != &default)
                            .map_or_else(|| default.clone(), |s| format!("{default} - {s}"));
                        SChapter {
                            url: format!("{}/{}", m.url, c["slug"].as_str().unwrap_or_default()),
                            name,
                            chapter_number: serde_json::from_value(c["number"].clone())
                                .unwrap_or_default(),
                            date_upload: date(c, "publishedAt"),
                            ..SChapter::default()
                        }
                    })
                    .collect()
            });
        Ok(MangaUpdate {
            manga: m,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (m, ch) = c
            .url
            .trim_start_matches('/')
            .split_once('/')
            .ok_or_else(|| SourceError::Other("Invalid chapter".into()))?;
        let v = self
            .get(&format!("{BASE}/api/mangas/{m}/chapters/{ch}/reader"))
            .await?;
        Ok(v.pointer("/pages")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .map_or_else(Vec::new, |a| {
                a.iter()
                    .enumerate()
                    .map(|(i, p)| Page {
                        index: i32::try_from(i).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: string(p, "coloredUrl").or_else(|| string(p, "url")),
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
            m.map(|m| format!("{BASE}/manga{}", m.url)),
            c.iter().map(|c| Some(format!("{BASE}{}", c.url))).collect(),
        ))
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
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
    ) -> Result<Fetched, SourceError> {
        let f = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(f)
    }
}
