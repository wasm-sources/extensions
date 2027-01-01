#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
const BASE_URL: &str = "https://yuri-island.com";
pub struct YuriIsland {
    info: SourceInfo,
    net: Net,
}
impl YuriIsland {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_221_155_126_394_885_393,
                name: "YuriIsland".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("YuriIsland ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
            net,
        }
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
#[async_trait]
impl Source for YuriIsland {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select(
                "Estado",
                &["Todos los estados", "En emisión", "Finalizada", "Pausada"],
            ),
            select(
                "Ordenar por",
                &["Más recientes", "Título A-Z", "Más capítulos"],
            ),
        ])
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
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE_URL}/#obra={}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE_URL}/#leer={}", c.url)))
                .collect(),
        ))
    }
    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut catalog = self.catalog().await?;
        catalog.works.sort_by_key(|w| std::cmp::Reverse(w.views));
        Ok(catalog.list())
    }
    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut catalog = self.catalog().await?;
        catalog.works.sort_by_key(|w| std::cmp::Reverse(w.updated));
        Ok(catalog.list())
    }
    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut catalog = self.catalog().await?;
        let state = |position| {
            filters
                .iter()
                .rev()
                .find(|f| f.position == position)
                .and_then(|f| f.select_state)
                .unwrap_or_default()
        };
        let status = state(0);
        let query = query.to_lowercase();
        catalog.works.retain(|w| {
            let matches = query.trim().is_empty()
                || [&w.title, &w.original, &w.author]
                    .into_iter()
                    .chain(&w.genres)
                    .any(|v| v.to_lowercase().contains(&query));
            matches
                && match status {
                    1 => w.status() == 1,
                    2 => w.status() == 2,
                    3 => w.status() == 6,
                    _ => true,
                }
        });
        match state(1) {
            1 => catalog.works.sort_by(|a, b| a.title.cmp(&b.title)),
            2 => {
                let mut max = HashMap::new();
                for c in &catalog.chapters {
                    max.entry(&c.work_id)
                        .and_modify(|n: &mut f64| *n = n.max(c.number))
                        .or_insert(c.number);
                }
                let count = |w: &Work| max.get(&w.id).copied().unwrap_or_default();
                catalog.works.sort_by(|a, b| count(b).total_cmp(&count(a)));
            }
            _ => {}
        }
        Ok(catalog.list())
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let catalog = self.catalog().await?;
        let work = catalog
            .works
            .into_iter()
            .find(|w| w.id == manga.url)
            .ok_or_else(|| {
                SourceError::Other("No se pudo encontrar información del manga".into())
            })?;
        let mut chapters: Vec<_> = catalog
            .chapters
            .into_iter()
            .filter(|c| c.work_id == work.id)
            .map(|c| SChapter {
                url: c.id,
                name: c.title,
                number: Some(ext_common::metadata::chapter_number_string(c.number)),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "Only the legacy chapter_number field requires f32"
                )]
                chapter_number: c.number as f32,
                date_upload: c.updated,
                memo: [("pages".to_owned(), serde_json::json!(c.pages))]
                    .into_iter()
                    .collect(),
                ..SChapter::default()
            })
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        let mut manga = work.manga();
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages = chapter
            .memo
            .get("pages")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| SourceError::Other("Missing pages".into()))?;
        pages
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let id = p
                    .as_str()
                    .ok_or_else(|| SourceError::Other("Invalid page ID".into()))?;
                Ok(Page {
                    index: i32::try_from(i).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!("{BASE_URL}/api/media/{id}")),
                    music_key: None,
                })
            })
            .collect()
    }
    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
fn select(name: &str, values: &[&str]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: values.iter().map(|s| (*s).into()).collect(),
        default: 0,
    }
}
#[derive(Deserialize)]
struct Catalog {
    works: Vec<Work>,
    chapters: Vec<Chapter>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Work {
    id: String,
    title: String,
    original: String,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    author: String,
    genres: Vec<String>,
    description: String,
    cover_id: String,
    updated: i64,
    views: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    id: String,
    work_id: String,
    number: f64,
    title: String,
    updated: i64,
    pages: Vec<String>,
}
impl Work {
    fn status(&self) -> i32 {
        match self.status.to_lowercase().as_str() {
            "en emisión" => 1,
            "finalizada" => 2,
            "pausada" => 6,
            _ => 0,
        }
    }
    fn manga(self) -> SManga {
        SManga {
            status: self.status(),
            url: self.id,
            title: Some(self.title),
            author: Some(self.author),
            description: Some(self.description),
            genre: Some(
                std::iter::once(self.kind)
                    .chain(self.genres)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            thumbnail_url: Some(format!("{BASE_URL}/api/media/{}", self.cover_id)),
            ..SManga::default()
        }
    }
}
impl Catalog {
    fn list(self) -> MangasPage {
        MangasPage {
            mangas: self.works.into_iter().map(Work::manga).collect(),
            has_next_page: false,
        }
    }
}
impl YuriIsland {
    async fn catalog(&self) -> Result<Catalog, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/library")))
            .await?
            .success()?;
        serde_json::from_str(&response.text()).map_err(|e| SourceError::Other(e.to_string()))
    }
}
