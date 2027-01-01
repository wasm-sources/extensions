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
use tokio::sync::mpsc::Sender;
use url::Url;
const BASE: &str = "https://bigsolo.org";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct BigSolo {
    info: SourceInfo,
    net: Net,
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn manga(v: &Value) -> SManga {
    SManga {
        url: format!("/{}", string(v, "slug")),
        title: Some(string(v, "title").into()),
        description: Some(string(v, "description").into()),
        artist: Some(string(v, "artist").into()),
        author: Some(string(v, "author").into()),
        genre: v["tags"].as_array().filter(|a| !a.is_empty()).map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        }),
        status: match string(v, "status") {
            "En cours" => 1,
            "Finis" | "Fini" => 2,
            _ => 0,
        },
        thumbnail_url: v
            .pointer("/cover/url_hq")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
            .map(str::to_owned),
        ..SManga::default()
    }
}
fn chapters(v: &Value) -> Vec<SChapter> {
    let Some(chapters) = v["chapters"].as_object() else {
        return vec![];
    };
    let mut result = chapters
        .iter()
        .filter(|(_, c)| !c["licensed"].as_bool().unwrap_or(false) && !c["source"].is_null())
        .map(|(number, c)| {
            let title = string(c, "title");
            let name = if chapters.len() > 1 {
                let vol = string(c, "volume");
                format!(
                    "{}Ch. {number}{}",
                    if vol.trim().is_empty() {
                        String::new()
                    } else {
                        format!("Vol. {vol} ")
                    },
                    if title.is_empty() {
                        String::new()
                    } else {
                        format!(" – {title}")
                    }
                )
            } else if title.is_empty() {
                "One Shot".into()
            } else {
                title.into()
            };
            SChapter {
                url: format!("/{}/{number}", string(v, "slug")),
                name,
                chapter_number: number.parse().unwrap_or(-1.0),
                date_upload: c["timestamp"].as_i64().unwrap_or_default() * 1000,
                scanlator: c["teams"].as_array().map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
                ..SChapter::default()
            }
        })
        .collect::<Vec<_>>();
    result.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
    result
}
impl BigSolo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: 4_410_528_266_393_104_437,
                name: "BigSolo".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("BigSolo ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some("bigsolo.org") {
            return Ok(None);
        }
        let parts = url
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect::<Vec<_>>);
        if parts.first() != Some(&"manga") || parts.len() < 2 {
            return Ok(None);
        }
        Ok(Some(manga(
            &self
                .json(&format!("/{}", *parts.get(1).ok_or(SourceError::NotFound)?))
                .await?,
        )))
    }
    async fn json(&self, path: &str) -> Result<Value, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE}/data/series{path}")))
            .await?
            .success()?;
        serde_json::from_str(&response.text()).map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn list(&self, popular: bool, query: &str) -> Result<MangasPage, SourceError> {
        let data = self.json("").await?;
        let mut items = if popular {
            data.pointer("/reco")
                .unwrap_or(&serde_json::Value::Null)
                .as_array()
                .cloned()
                .unwrap_or_default()
        } else {
            ["series", "os"]
                .iter()
                .flat_map(|key| {
                    data.get(key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
        };
        if !popular {
            items.sort_by_key(|v| {
                std::cmp::Reverse(
                    v.pointer("/last_chapter/timestamp")
                        .unwrap_or(&serde_json::Value::Null)
                        .as_i64(),
                )
            });
        }
        let q = query.to_lowercase();
        Ok(MangasPage {
            mangas: items
                .iter()
                .filter(|v| {
                    q.trim().is_empty()
                        || string(v, "title").to_lowercase().contains(&q)
                        || string(v, "ja_title").to_lowercase().contains(&q)
                        || v["alternative_titles"].as_array().is_some_and(|a| {
                            a.iter()
                                .any(|s| s.as_str().unwrap_or_default().to_lowercase().contains(&q))
                        })
                })
                .map(manga)
                .collect(),
            has_next_page: false,
        })
    }
}
#[async_trait]
impl Source for BigSolo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.list(true, "").await
    }
    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.list(false, "").await
    }
    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            return Ok(MangasPage {
                mangas: self.get_manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.list(false, query).await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn manga_update(
        &self,
        m: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let v = self.json(&m.url).await?;
        let mut manga = manga(&v);
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: chapters(&v),
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let v = self.json(&c.url).await?;
        Ok(v.pointer("/images")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .map_or_default(|a| {
                a.iter()
                    .enumerate()
                    .filter_map(|(i, v)| {
                        Some(Page {
                            index: i32::try_from(i).ok()?,
                            url: String::new(),
                            image_url: Some(v.as_str()?.into()),
                            music_key: None,
                        })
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
            c.iter()
                .map(|c| Some(format!("{BASE}/manga{}", c.url)))
                .collect(),
        ))
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let r = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(r)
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
#[test]
fn chapter_order() {
    let v = serde_json::json!({"slug":"a","chapters":{"1":{"title":"","timestamp":1,"source":{}},"2":{"title":"x","timestamp":2,"source":{}}}});
    let c = chapters(&v);
    assert_eq!(c.first().unwrap().name, "Ch. 2 – x");
    assert_eq!(c.get(1).unwrap().date_upload, 1000);
}
