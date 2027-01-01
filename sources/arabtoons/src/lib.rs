mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use dto::{Browse, Card, Chapter, Data, Details, Items, Pages};
use ext_common::api::{
    Filter, FilterChange, MangaUpdate, MangasPage, Page, SChapter, SManga, Source, SourceError,
    SourceInfo,
};
use ext_common::{Net, Request};
use filters::Genre;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use tokio::sync::OnceCell;
use url::Url;

const BASE: &str = "https://arabtoons.net";
pub struct ArabToons {
    info: SourceInfo,
    net: Net,
    genres: OnceCell<Vec<Genre>>,
}

fn other<E: ToString + ?Sized>(error: &E) -> SourceError {
    SourceError::Other(error.to_string())
}

fn path_url(prefix: &str, segments: &[&str]) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE).map_err(|e| other(&e))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Unsupported)?
        .extend(prefix.split('/'))
        .extend(segments);
    Ok(url.into())
}

fn decode(segment: &str) -> String {
    let encoded = segment.replace('+', "%2B").replace('&', "%26");
    url::form_urlencoded::parse(format!("v={encoded}").as_bytes())
        .next()
        .map_or_else(String::new, |(_, v)| v.into_owned())
}

fn slug(m: &SManga) -> Result<String, SourceError> {
    let Some(path) = m
        .memo
        .get("path")
        .and_then(|v| v.as_str())
        .or_else(|| m.url.starts_with('/').then_some(m.url.as_str()))
    else {
        return Ok(m.url.clone());
    };
    let url = Url::parse(BASE)
        .and_then(|base| base.join(path))
        .map_err(|e| other(&e))?;
    url.path_segments()
        .and_then(|mut s| s.nth(1))
        .map(decode)
        .ok_or_else(|| {
            other("java.lang.IndexOutOfBoundsException: Index 1 out of bounds for length 1")
        })
}

fn chapter_url(c: &SChapter, prefix: &str) -> Result<String, SourceError> {
    let path = c
        .memo
        .get("mangaPath")
        .and_then(|v| v.as_str())
        .map(|p| format!("{p}{}", c.url))
        .or_else(|| c.url.starts_with('/').then(|| c.url.clone()));
    let Some(path) = path else {
        return path_url(prefix, &c.url.split('/').collect::<Vec<_>>());
    };
    let url = Url::parse(BASE)
        .and_then(|base| base.join(&path))
        .map_err(|e| other(&e))?;
    let parts = url
        .path_segments()
        .ok_or(SourceError::Unsupported)?
        .skip(1)
        .filter(|s| !s.is_empty())
        .map(decode)
        .collect::<Vec<_>>();
    path_url(prefix, &parts.join("/").split('/').collect::<Vec<_>>())
}

impl ArabToons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let name = "عرب تونز";
        Self {
            net,
            genres: OnceCell::new(),
            info: SourceInfo {
                id: 2_424_761_902_286_195_560,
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

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let mut request = Request::get(url);
        request
            .headers
            .push(("X-Requested-With".into(), "XMLHttpRequest".into()));
        let response = self.net.send(request).await?.success()?;
        Ok(serde_json::from_str::<Data<T>>(&response.text())
            .map_err(|e| other(&e))?
            .data)
    }

    async fn genres(&self) -> Result<&Vec<Genre>, SourceError> {
        self.genres
            .get_or_try_init(|| async { self.get(&format!("{BASE}/api/browse/genres")).await })
            .await
    }

    async fn browse(&self, params: &str) -> Result<MangasPage, SourceError> {
        let data: Browse = self.get(&format!("{BASE}/api/browse?{params}")).await?;
        Ok(MangasPage {
            mangas: data.items.into_iter().map(Card::manga).collect(),
            has_next_page: data.pagination.has_next_page,
        })
    }
    async fn details(&self, slug: &str) -> Result<Details, SourceError> {
        self.get(&path_url("api/manga", &[slug])?).await
    }
    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        Ok(self
            .details(&slug(manga)?)
            .await?
            .recommendations
            .into_iter()
            .map(Card::manga)
            .collect())
    }
}

#[async_trait]
impl Source for ArabToons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let result = filters::list(self.genres.get().map(Vec::as_slice));
        let _preload = self.genres().await;
        Ok(result)
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(&format!("page={page}&sort=views_count")).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(&format!("page={page}")).await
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
            let mut mangas = Vec::new();
            if url.host_str() == Some("arabtoons.net")
                && let Some(mut parts) = url.path_segments()
                && parts.next() == Some("manga")
                && let Some(part) = parts.next().filter(|s| !s.is_empty())
            {
                let manga = SManga {
                    url: decode(part),
                    ..Default::default()
                };
                mangas.push(self.manga_update(manga, vec![], true, false).await?.manga);
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let genres = if filters.iter().any(|c| c.position >= 3) {
            self.genres().await?.as_slice()
        } else {
            &[]
        };
        self.browse(&filters::search(page, query, filters, genres))
            .await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        details: bool,
        fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug(&manga)?;
        let mut id = manga
            .memo
            .get("mangaId")
            .and_then(serde_json::Value::as_i64)
            .and_then(|i| i32::try_from(i).ok());
        if details || (fetch && id.is_none()) {
            let metadata = self.details(&slug).await?.manga_details;
            id.get_or_insert(metadata.id);
            metadata.apply(&mut manga);
        }
        if fetch {
            let id = id.ok_or(SourceError::Unsupported)?;
            let list: Items<Chapter> = self.get(&format!("{BASE}/api/manga/{id}/chapters")).await?;
            chapters = list.items.into_iter().map(|c| c.chapter(&slug)).collect();
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data: Pages = self.get(&chapter_url(c, "api/manga")?).await?;
        data.images
            .into_iter()
            .enumerate()
            .map(|(i, image)| {
                Ok(Page {
                    index: i32::try_from(i).map_err(|e| other(&e))?,
                    url: String::new(),
                    image_url: Some(path_url(
                        "storage/mangas",
                        &[&data.manga_dir, &data.chapter_dir, &image.name],
                    )?),
                    music_key: None,
                })
            })
            .collect()
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| path_url("manga", &[&slug(m)?])).transpose()?,
            c.iter()
                .map(|c| chapter_url(c, "manga").map(Some))
                .collect::<Result<_, _>>()?,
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
