mod dto;
mod firestore;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{AtHomeDto, ChapterDto, ChapterPagesDto, MangaDto};
use crate::firestore::Document;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lazy-monki-scans.netlify.app";
const PROJECT: &str = "lazymonkiscan";
const API_KEY: &str = "AIzaSyCf2juYah43MfbuEtGndbh08zzC2tN4m8E";
const DATA_PATH: &str = "artifacts/lazymonki-public/public/data";
const MANGADEX_API: &str = "https://api.mangadex.org";
const STORED_IMAGE_PREFIX: &str = "firestore:img:";
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

const MANGA_LIST_FIELDS: &[&str] = &["title", "coverUrl", "genres", "views", "createdAt"];
const CHAPTER_FIELDS: &[&str] = &[
    "mangaId",
    "number",
    "chapterNumber",
    "title",
    "type",
    "createdAt",
];

pub struct LazyMonkiScans {
    info: SourceInfo,
    net: Net,
}

impl LazyMonkiScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "en" {
            7_621_495_388_133_559_436
        } else {
            0
        };
        Self {
            info: SourceInfo {
                id,
                name: "Lazy Monki Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Lazy Monki Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_mangas(&self, fields: &[&str]) -> Result<Vec<(String, MangaDto)>, SourceError> {
        let documents = firestore::list_all_documents(
            &self.net,
            PROJECT,
            &format!("{DATA_PATH}/mangas"),
            API_KEY,
            300,
            fields,
        )
        .await?;
        documents
            .into_iter()
            .map(|document| {
                let manga = decode::<MangaDto>(&document)?;
                Ok((document.id, manga))
            })
            .collect()
    }

    async fn fetch_chapters(
        &self,
        fields: &[&str],
        manga_id: Option<&str>,
    ) -> Result<Vec<(String, ChapterDto)>, SourceError> {
        let documents = firestore::list_all_documents(
            &self.net,
            PROJECT,
            &format!("{DATA_PATH}/chapters"),
            API_KEY,
            300,
            fields,
        )
        .await?;
        let mut chapters = Vec::new();
        for document in documents {
            let document_manga = document.fields.get("mangaId").and_then(Value::as_str);
            let Some(document_manga) = document_manga else {
                continue;
            };
            if manga_id.is_some_and(|wanted| wanted != document_manga) {
                continue;
            }
            chapters.push((document.id.clone(), decode::<ChapterDto>(&document)?));
        }
        Ok(chapters)
    }

    fn cover_url(id: &str, cover: Option<&str>) -> Option<String> {
        let cover = cover?;
        if cover.is_empty() {
            return None;
        }
        if cover.starts_with("data:") {
            return Some(firestore::document_url(
                PROJECT,
                &format!("{DATA_PATH}/mangas/{id}"),
                API_KEY,
                &["coverUrl"],
            ));
        }
        Some(cover.to_owned())
    }

    fn manga_from(id: &str, manga: &MangaDto) -> SManga {
        manga.to_s_manga(
            id,
            Self::cover_url(id, manga.cover_url.as_deref()).as_deref(),
        )
    }

    fn manga_details(id: &str, manga: &MangaDto) -> SManga {
        manga.to_s_manga_details(
            id,
            Self::cover_url(id, manga.cover_url.as_deref()).as_deref(),
        )
    }

    async fn document_manga(&self, id: &str) -> Result<MangaDto, SourceError> {
        let document = firestore::get_document(
            &self.net,
            PROJECT,
            &format!("{DATA_PATH}/mangas/{id}"),
            API_KEY,
            &[],
        )
        .await?;
        decode(&document)
    }

    async fn chapters_of(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = self.fetch_chapters(CHAPTER_FIELDS, Some(manga_id)).await?;
        chapters.sort_by(|left, right| right.1.list_order().total_cmp(&left.1.list_order()));
        Ok(chapters
            .into_iter()
            .map(|(id, chapter)| chapter.to_s_chapter(&id))
            .collect())
    }

    async fn page_urls(&self, chapter: &SChapter) -> Result<Vec<String>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let id = query_parameter(&url, "chapter")?;
        let document = firestore::get_document(
            &self.net,
            PROJECT,
            &format!("{DATA_PATH}/chapters/{id}"),
            API_KEY,
            &["pages", "source", "externalId"],
        )
        .await?;
        let pages: ChapterPagesDto = decode(&document)?;
        if pages.source.as_deref() == Some("mangadex") {
            let external = pages.external_id.as_deref().unwrap_or("null");
            let response = self
                .net
                .send(
                    Request::get(format!("{MANGADEX_API}/at-home/server/{external}"))
                        .header("User-Agent", "Tachiyomi"),
                )
                .await?
                .success()?;
            let at_home: AtHomeDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
            return Ok(at_home.image_urls());
        }
        Ok(pages
            .image_urls()
            .into_iter()
            .map(|page| {
                page.strip_prefix(STORED_IMAGE_PREFIX).map_or_else(
                    || page.clone(),
                    |id| {
                        firestore::document_url(
                            PROJECT,
                            &format!("{DATA_PATH}/images/{id}"),
                            API_KEY,
                            &["data"],
                        )
                    },
                )
            })
            .collect())
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        if stored_image_field(url).is_some() {
            stored_image(&response)
        } else {
            Ok(response.into_fetched())
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(document: &Document) -> Result<T, SourceError> {
    serde_json::from_value(Value::Object(document.fields.clone()))
        .map_err(|error| SourceError::Other(format!("json: {error}")))
}

fn stored_image_field(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    if url.host_str()? != "firestore.googleapis.com" {
        return None;
    }
    url.query_pairs()
        .filter(|(name, _)| name == "mask.fieldPaths")
        .map(|(_, value)| value.into_owned())
        .find(|value| value == "data" || value == "coverUrl")
}

fn stored_image(response: &Response) -> Result<Fetched, SourceError> {
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|error| SourceError::Other(format!("json: {error}")))?;
    let fields = value.get("fields").and_then(Value::as_object);
    let data = fields
        .and_then(|fields| {
            fields
                .iter()
                .find(|(name, _)| *name == "data" || *name == "coverUrl")
        })
        .and_then(|(_, value)| value.get("stringValue"))
        .and_then(Value::as_str)
        .ok_or(SourceError::Io {
            host_unreachable: false,
        })?;
    let content_type = data
        .split_once("data:")
        .map_or("image/jpeg", |(_, rest)| {
            rest.split(';').next().unwrap_or("image/jpeg")
        })
        .to_owned();
    let encoded = data.split_once("base64,").map_or(data, |(_, rest)| rest);
    let body = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| SourceError::Other(format!("base64: {error}")))?;
    Ok(Fetched { content_type, body })
}

fn query_parameter(url: &str, name: &str) -> Result<String, SourceError> {
    Url::parse(url)
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        })
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
}

fn manga_id_from_url(url: &str) -> Result<String, SourceError> {
    query_parameter(url, "manga")
}

fn manga_id(manga: &SManga) -> Result<String, SourceError> {
    manga_id_from_url(&format!("{BASE_URL}{}", manga.url))
}

fn sorted_by_views(mut mangas: Vec<(String, MangaDto)>) -> Vec<(String, MangaDto)> {
    mangas.sort_by_key(|manga| std::cmp::Reverse(manga.1.views));
    mangas
}

#[async_trait]
impl Source for LazyMonkiScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas = sorted_by_views(self.fetch_mangas(MANGA_LIST_FIELDS).await?);
        Ok(MangasPage {
            mangas: mangas
                .iter()
                .map(|(id, manga)| Self::manga_from(id, manga))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let chapters = self.fetch_chapters(&["mangaId", "createdAt"], None).await?;
        let mut last_update: HashMap<String, i64> = HashMap::new();
        for (_, chapter) in &chapters {
            let entry = last_update
                .entry(chapter.manga_id.clone())
                .or_insert_with(|| chapter.created_at_millis());
            *entry = (*entry).max(chapter.created_at_millis());
        }
        let mut mangas = self.fetch_mangas(MANGA_LIST_FIELDS).await?;
        mangas.sort_by(|left, right| {
            let left_update = last_update
                .get(&left.0)
                .copied()
                .unwrap_or_else(|| left.1.created_at_millis());
            let right_update = last_update
                .get(&right.0)
                .copied()
                .unwrap_or_else(|| right.1.created_at_millis());
            right_update.cmp(&left_update)
        });
        Ok(MangasPage {
            mangas: mangas
                .iter()
                .map(|(id, manga)| Self::manga_from(id, manga))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let wanted = query.trim().to_lowercase();
        let mangas = sorted_by_views(self.fetch_mangas(MANGA_LIST_FIELDS).await?)
            .into_iter()
            .filter(|(_, manga)| manga.title.to_lowercase().contains(&wanted))
            .map(|(id, manga)| Self::manga_from(&id, &manga))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga_id(&manga)?;
        let mut manga = if fetch_details {
            let details = self.document_manga(&id).await?;
            Self::manga_details(&id, &details)
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapters_of(&id).await?
        } else {
            chapters
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let urls = self.page_urls(chapter).await?;
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
