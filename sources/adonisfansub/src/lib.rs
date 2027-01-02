mod html;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, select_first};
use crate::parse::{parse_catalog, parse_chapters, parse_details, parse_genres, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 8_964_063_758_548_358_169;
const BASE_URL: &str = "https://manga.adonisfansub.com";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const ORDER_OPTIONS: &[(&str, &str)] = &[
    ("Son güncellenen", ""),
    ("En popüler", "popular"),
    ("En yüksek puan", "rating"),
    ("Yeni eklenen", "latest"),
    ("A-Z", "title"),
    ("Z-A", "titlereverse"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Çizgi Roman", "Comic"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Devam Ediyor", "Ongoing"),
    ("Tamamlandı", "Completed"),
    ("Ara Verdi", "Hiatus"),
    ("Bırakıldı", "Dropped"),
];

pub struct AdonisFansub {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl AdonisFansub {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Adonis Fansub".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Adonis Fansub ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            genres: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Some(cached) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let (document, _) = self.get_document(&format!("{BASE_URL}/manga/")).await?;
        let genres = parse_genres(&document)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn build_filters(genres: Option<&[(String, String)]>) -> Vec<Filter> {
        let mut list = vec![
            Filter::Header {
                name: "Metin aramasında filtreler uygulanmaz".to_owned(),
            },
            Filter::Select {
                name: "Sırala".to_owned(),
                values: ORDER_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Format".to_owned(),
                values: TYPE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Durum".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        if let Some(items) = genres {
            list.push(Filter::Group {
                name: "Türler".to_owned(),
                filters: items
                    .iter()
                    .map(|(name, _)| Filter::TriState {
                        name: name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
        } else {
            list.push(Filter::Separator {
                name: String::new(),
            });
            list.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        list
    }

    fn build_search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<String, SourceError> {
        let base_path = if page > 1 {
            format!("{BASE_URL}/manga/page/{page}/")
        } else {
            format!("{BASE_URL}/manga/")
        };
        let mut url =
            Url::parse(&base_path).map_err(|error| SourceError::Other(error.to_string()))?;
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            url.query_pairs_mut().append_pair("s", trimmed);
            return Ok(url.into());
        }
        let cached_genres = self.genres.lock().ok().and_then(|guard| guard.clone());
        let mut pairs = url.query_pairs_mut();
        for change in filters {
            match change.position {
                1 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, value)) = ORDER_OPTIONS.get(index)
                        && !value.is_empty()
                    {
                        pairs.append_pair("order", value);
                    }
                }
                2 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, value)) = TYPE_OPTIONS.get(index)
                        && !value.is_empty()
                    {
                        pairs.append_pair("type", value);
                    }
                }
                3 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && let Some((_, value)) = STATUS_OPTIONS.get(index)
                        && !value.is_empty()
                    {
                        pairs.append_pair("status", value);
                    }
                }
                4 => {
                    if let Some(genres) = cached_genres.as_ref()
                        && let Some(child) = change.group_change.as_deref()
                        && let Ok(index) = usize::try_from(child.position)
                        && let Some((_, slug)) = genres.get(index)
                    {
                        match child.tri_state {
                            Some(TriState::Include) => {
                                pairs.append_pair("genre[]", slug);
                            }
                            Some(TriState::Exclude) => {
                                pairs.append_pair("exclude_genre[]", slug);
                            }
                            Some(TriState::Ignore) | None => {}
                        }
                    }
                }
                _ => {}
            }
        }
        drop(pairs);
        if url.query() == Some("") {
            url.set_query(None);
        }
        Ok(url.into())
    }
}

#[async_trait]
impl Source for AdonisFansub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let popular_filter = FilterChange {
            position: 1,
            select_state: Some(1),
            ..Default::default()
        };
        self.search(page, "", &[popular_filter]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.build_search_url(page, query, filters)?;
        let (document, base) = self.get_document(&url).await?;
        parse_catalog(&document, &base)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let filters = Self::build_filters(None);
        let _preload = self.load_genres().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (document, base) = self.get_document(&url).await?;
        let details = parse_details(&manga.url, &document, &base)?;
        let chapters = parse_chapters(&document, &base)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let (document, base) = self.get_document(&url).await?;
        parse_pages(&document, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        let Ok(base) = Url::parse(BASE_URL) else {
            return Ok(false);
        };
        Ok(parsed.host_str() == base.host_str() && parsed.path().len() > 1)
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|_err| SourceError::NotFound)?;
        let base = Url::parse(BASE_URL).map_err(|_err| SourceError::NotFound)?;
        if parsed.host_str() != base.host_str() {
            return Err(SourceError::NotFound);
        }
        let segments: Vec<&str> = parsed
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect);
        let series_url = if segments.first().copied() == Some("manga") {
            parsed
        } else {
            let (document, doc_base) = self.get_document(url).await?;
            let back =
                select_first(&document, "a.am-reader-bar__back")?.ok_or(SourceError::NotFound)?;
            Url::parse(&abs_url(&doc_base, back, "href")).map_err(|_err| SourceError::NotFound)?
        };
        let slug = series_url
            .path_segments()
            .and_then(|mut iter| iter.nth(1))
            .filter(|segment| !segment.is_empty())
            .ok_or(SourceError::NotFound)?;
        let stub = SManga {
            url: format!("/manga/{slug}/"),
            title: Some(String::new()),
            ..Default::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
        })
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
}
