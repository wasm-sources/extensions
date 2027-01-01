#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::iter::once;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dto::{
    AlternativeName, ApiResponse, Catalogue, Home, Joint, NamedValue, Reader, Scan, WorkCard,
    WorkContent, WorkDetails,
};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://api.ichijoutranslations.com/api";
const BASE_URL: &str = "https://ichijoutranslations.com";
const STORAGE_HOST: &str = "ichijou.5e9b7ae62dde081ed360e85531f7d92e.r2.cloudflarestorage.com";
const WORK_TYPES: [i64; 4] = [13, 14, 15, 16];
const TYPE_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;
const GENRE_POSITION: i32 = 2;
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";

pub struct Ichijou {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    genres: Mutex<Option<Vec<String>>>,
}

impl Ichijou {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 969_093_245_723_045_798,
                name: "Ichijou Translations".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Ichijou Translations ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|genres| genres.clone())
    }

    async fn api<T: DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        self.rate.wait(1, 1);
        let request =
            Request::get(format!("{API_URL}/{path}")).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let wrapped: ApiResponse<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(wrapped.data)
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let genres: Vec<NamedValue> = self.api("home/genres").await?;
        if let Ok(mut cache) = self.genres.lock() {
            *cache = Some(genres.into_iter().map(|genre| genre.name).collect());
        }
        Ok(())
    }

    async fn catalogue(&self, query: &str, types: &[i64]) -> Result<Vec<WorkCard>, SourceError> {
        let mut works = Vec::new();
        for &kind in types {
            let mut page = 1;
            loop {
                let encoded = form_urlencoded::Serializer::new(String::new())
                    .extend_pairs([
                        ("page", page.to_string()),
                        ("limit", "24".to_owned()),
                        ("type", kind.to_string()),
                        ("search", query.to_owned()),
                        ("sortBy", "title".to_owned()),
                        ("sortOrder", "ASC".to_owned()),
                    ])
                    .finish();
                let catalogue: Catalogue = self.api(&format!("home/explore?{encoded}")).await?;
                works.extend(catalogue.data);
                if !catalogue.meta.has_next {
                    break;
                }
                page += 1;
            }
        }
        Ok(works)
    }

    async fn groups(&self, id: &str) -> Result<Vec<String>, SourceError> {
        let scan: Option<Scan> = self.api(&format!("home/scans/work/{id}")).await?;
        let joints: Vec<Joint> = self.api(&format!("home/getWorkJoints/work/{id}")).await?;
        let names = scan
            .map(|scan| scan.name)
            .into_iter()
            .chain(joints.into_iter().map(|joint| joint.scan.name));
        let mut seen = std::collections::HashSet::new();
        Ok(names.filter(|name| seen.insert(name.clone())).collect())
    }

    async fn reader_images(
        &self,
        work_id: &str,
        chapter_id: &str,
    ) -> Result<Vec<dto::PageImage>, SourceError> {
        let reader: Reader = self
            .api(&format!("home/works/{work_id}/chapters/{chapter_id}"))
            .await?;
        Ok(reader.chapter.images)
    }

    async fn refreshed_image(&self, url: &str) -> Result<Option<Response>, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(None);
        };
        if parsed.host_str() != Some(STORAGE_HOST) {
            return Ok(None);
        }
        let ids: Vec<i64> = parsed
            .fragment()
            .unwrap_or_default()
            .split('/')
            .filter_map(|part| part.parse().ok())
            .collect();
        let &[work_id, chapter_id, page_index] = ids.as_slice() else {
            return Ok(None);
        };
        let images = self
            .reader_images(&work_id.to_string(), &chapter_id.to_string())
            .await
            .map_err(|error| SourceError::Other(format!("Unable to refresh image: {error}")))?;
        let Some(image) = images.iter().find(|image| image.page_index == page_index) else {
            return Ok(None);
        };
        self.net
            .send(Request::get(image.image_url.clone()))
            .await
            .map(Some)
    }
}

fn page(mangas: Vec<SManga>) -> MangasPage {
    MangasPage {
        mangas,
        has_next_page: false,
    }
}

fn memo_text(memo: &serde_json::Map<String, Value>, key: &str) -> String {
    memo.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn with_fragment(url: &str, fragment: &str) -> Result<String, SourceError> {
    let mut parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
    parsed.set_fragment(Some(fragment));
    Ok(parsed.to_string())
}

#[async_trait]
impl Source for Ichijou {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Select {
                name: "Tipo".to_owned(),
                values: ["Todos", "Manga", "Manhwa", "Manhua", "One Shot"]
                    .map(str::to_owned)
                    .to_vec(),
                default: 0,
            },
            Filter::Select {
                name: "Orden".to_owned(),
                values: ["Popularidad", "Título (A-Z)", "Título (Z-A)"]
                    .map(str::to_owned)
                    .to_vec(),
                default: 0,
            },
        ];
        if let Some(genres) = self.cached_genres() {
            if !genres.is_empty() {
                filters.push(Filter::Select {
                    name: "Género".to_owned(),
                    values: once("Todos".to_owned()).chain(genres).collect(),
                    default: 0,
                });
            }
            return Ok(filters);
        }
        let _preload = self.load_genres().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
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
        let mut works = self.catalogue("", &WORK_TYPES).await?;
        works.sort_by_key(|work| std::cmp::Reverse(work.view_count));
        Ok(page(works.iter().map(WorkCard::to_smanga).collect()))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let works = self.catalogue("", &WORK_TYPES).await?;
        let home: Home = self.api("home").await?;
        let mut seen = std::collections::HashSet::new();
        let mangas = home
            .new_chapters_mangas
            .iter()
            .filter(|update| seen.insert(update.work_id))
            .filter_map(|update| works.iter().rev().find(|work| work.id == update.work_id))
            .map(WorkCard::to_smanga)
            .collect();
        Ok(page(mangas))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let type_state = select_state(filters, TYPE_POSITION);
        let types = match type_state {
            0 => WORK_TYPES.to_vec(),
            state => vec![
                *WORK_TYPES
                    .get(state - 1)
                    .ok_or_else(|| SourceError::Other(format!("type {state} out of range")))?,
            ],
        };
        let mut works = self.catalogue(query, &types).await?;
        let genre_state = select_state(filters, GENRE_POSITION);
        let genre = match genre_state {
            0 => None,
            state => self
                .cached_genres()
                .and_then(|genres| genres.get(state - 1).cloned()),
        };
        if let Some(genre) = genre {
            works.retain(|work| work.has_genre(&genre));
        }
        match select_state(filters, SORT_POSITION) {
            1 => works.sort_by_key(|work| work.title.to_lowercase()),
            2 => works.sort_by_key(|work| std::cmp::Reverse(work.title.to_lowercase())),
            _ => works.sort_by_key(|work| std::cmp::Reverse(work.view_count)),
        }
        Ok(page(works.iter().map(WorkCard::to_smanga).collect()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.clone();
        let groups = self.groups(&id).await?;
        let mut updated = if fetch_details {
            let work: WorkDetails = self.api(&format!("home/works/{id}")).await?;
            let genres: Vec<NamedValue> = self.api(&format!("home/genres/work/{id}")).await?;
            let alternatives: Vec<AlternativeName> = self
                .api(&format!("home/getAlternativeNames/work/{id}"))
                .await?;
            work.to_smanga(&genres, &alternatives, &groups)
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            let content: WorkContent = self.api(&format!("home/getContentWork/work/{id}")).await?;
            let scanlator = (!groups.is_empty()).then(|| groups.join(", "));
            content.to_chapters(&id, &memo_text(&manga.memo, "slug"), scanlator.as_deref())
        } else {
            chapters
        };
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            format!(
                "{BASE_URL}/obras/{}-{}",
                manga.url,
                memo_text(&manga.memo, "slug")
            )
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/obras/{}-{}/capitulo/{}-{}",
                    memo_text(&chapter.memo, "workId"),
                    memo_text(&chapter.memo, "workSlug"),
                    chapter.url,
                    memo_text(&chapter.memo, "slug"),
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let work_id = memo_text(&chapter.memo, "workId");
        let mut images = self.reader_images(&work_id, &chapter.url).await?;
        images.sort_by_key(|image| image.page_index);
        images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let fragment = format!("{work_id}/{}/{}", chapter.url, image.page_index);
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(with_fragment(&image.image_url, &fragment)?),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let response = self.net.send(Request::get(url.clone())).await?;
        let response = if response.code == 403 {
            self.refreshed_image(&url).await?.unwrap_or(response)
        } else {
            response
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(response.success()?.into_fetched())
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
