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

use crate::html::document_base;
use crate::parse::{
    FilterData, PagesResponse, parse_catalog, parse_chapters, parse_details, parse_filter_data,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 3_085_621_864_891_574_850;
const BASE_URL: &str = "https://mangashelter.com";
const FILTER_HINT: &str = "Натисніть «Скинути», щоб завантажити фільтри";
const PAGES_PAGINATION: i32 = 10;

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Будь-який тип", ""),
    ("Манґа", "manga"),
    ("Манхва", "manhwa"),
    ("Комікси", "comics"),
];

pub struct MangaShelter {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    filter_data: Mutex<Option<FilterData>>,
}

impl MangaShelter {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaShelter".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("MangaShelter ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            filter_data: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn load_filter_data(&self) -> Result<FilterData, SourceError> {
        if let Some(cached) = self.filter_data.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let (document, _) = self.get_document(&format!("{BASE_URL}/library/")).await?;
        let data = parse_filter_data(&document)?;
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    fn build_filters(data: Option<&FilterData>) -> Vec<Filter> {
        let mut list = vec![Filter::Select {
            name: "Тип".to_owned(),
            values: TYPE_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }];
        if let Some(loaded) = data {
            if !loaded.genres.is_empty() {
                list.push(Filter::Group {
                    name: "Жанри".to_owned(),
                    filters: loaded
                        .genres
                        .iter()
                        .map(|(name, _)| Filter::TriState {
                            name: name.clone(),
                            default: TriState::Ignore,
                        })
                        .collect(),
                });
            }
            if !loaded.authors.is_empty() {
                list.push(select_filter("Автор", &loaded.authors));
            }
            if !loaded.translators.is_empty() {
                list.push(select_filter("Автор перекладу", &loaded.translators));
            }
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

    fn build_catalog_url(
        &self,
        page: i32,
        query: Option<&str>,
        filters: &[FilterChange],
    ) -> String {
        let cached = self.filter_data.lock().ok().and_then(|guard| guard.clone());
        let mut query_parts: Vec<String> = Vec::new();
        let (genre_pos, author_pos, translator_pos) = dynamic_positions(cached.as_ref());
        for change in filters {
            if change.position == 0 {
                if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && let Some((_, value)) = TYPE_OPTIONS.get(index)
                    && !value.is_empty()
                {
                    query_parts.push(format!("manga_type={}", encode_param(value)));
                }
            } else if Some(change.position) == genre_pos {
                if let Some(data) = cached.as_ref()
                    && let Some(child) = change.group_change.as_deref()
                    && let Ok(index) = usize::try_from(child.position)
                    && let Some((_, value)) = data.genres.get(index)
                {
                    match child.tri_state {
                        Some(TriState::Include) => query_parts.push(format!("category={value}")),
                        Some(TriState::Exclude) => {
                            query_parts.push(format!("exclude_category={value}"));
                        }
                        Some(TriState::Ignore) | None => {}
                    }
                }
            } else if Some(change.position) == author_pos {
                if let Some(data) = cached.as_ref()
                    && let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && let Some((_, value)) = data.authors.get(index)
                    && !value.trim().is_empty()
                {
                    query_parts.push(format!("author={value}"));
                }
            } else if Some(change.position) == translator_pos
                && let Some(data) = cached.as_ref()
                && let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                && let Some((_, value)) = data.translators.get(index)
                && !value.trim().is_empty()
            {
                query_parts.push(format!("translated_author={value}"));
            }
        }
        if let Some(text) = query.filter(|text| !text.trim().is_empty()) {
            query_parts.push(format!("q={}", encode_param(text)));
        }
        query_parts.push(format!("page={page}"));
        format!("{BASE_URL}/library/?{}", query_parts.join("&"))
    }
}

fn select_filter(name: &str, options: &[(String, String)]) -> Filter {
    let default = options
        .iter()
        .position(|(_, value)| value.is_empty())
        .and_then(|idx| i32::try_from(idx).ok())
        .unwrap_or(0);
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|(label, _)| label.clone()).collect(),
        default,
    }
}

fn dynamic_positions(data: Option<&FilterData>) -> (Option<i32>, Option<i32>, Option<i32>) {
    let Some(loaded) = data else {
        return (None, None, None);
    };
    let mut next = 1_i32;
    let genre_pos = if loaded.genres.is_empty() {
        None
    } else {
        let pos = next;
        next += 1;
        Some(pos)
    };
    let author_pos = if loaded.authors.is_empty() {
        None
    } else {
        let pos = next;
        next += 1;
        Some(pos)
    };
    let translator_pos = if loaded.translators.is_empty() {
        None
    } else {
        Some(next)
    };
    (genre_pos, author_pos, translator_pos)
}

fn encode_param(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

#[async_trait]
impl Source for MangaShelter {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.build_catalog_url(page, None, &[]);
        let (document, base) = self.get_document(&url).await?;
        parse_catalog(&document, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.build_catalog_url(page, Some(query), filters);
        let (document, base) = self.get_document(&url).await?;
        parse_catalog(&document, &base)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(data) = self.filter_data.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(Self::build_filters(Some(&data)));
        }
        let filters = Self::build_filters(None);
        let _preload = self.load_filter_data().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/manga/{}", manga.url);
        let (document, base) = self.get_document(&url).await?;
        let details = parse_details(&manga.url, &document, &base)?;
        let chapters = parse_chapters(&manga.url, &document, &base)?;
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
        let manga_url = manga.map(|item| format!("{BASE_URL}/manga/{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/manga/read/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let first_url = format!(
            "{BASE_URL}/api/manga-pages/{}/?offset=0&limit={PAGES_PAGINATION}",
            chapter.url
        );
        let response = self.net.send(Request::get(first_url)).await?.success()?;
        let data: PagesResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let total = data.total;
        let mut pages: Vec<Page> = data
            .items
            .into_iter()
            .map(parse::PageDto::into_page)
            .collect();
        if total > PAGES_PAGINATION {
            let total_pages = ((total + PAGES_PAGINATION - 1) / PAGES_PAGINATION).max(2);
            for page_idx in 2..=total_pages {
                let offset = (page_idx - 1) * PAGES_PAGINATION;
                let url = format!(
                    "{BASE_URL}/api/manga-pages/{}/?offset={offset}&limit={PAGES_PAGINATION}",
                    chapter.url
                );
                let resp = self.net.send(Request::get(url)).await?.success()?;
                let extra: PagesResponse = serde_json::from_str(&resp.text())
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                pages.extend(extra.items.into_iter().map(parse::PageDto::into_page));
            }
        }
        Ok(pages)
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
        if parsed.host_str() != base.host_str() {
            return Ok(false);
        }
        let segments: Vec<&str> = parsed
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect);
        Ok(segments.first().copied() == Some("manga")
            && segments.get(1).is_some_and(|segment| !segment.is_empty()))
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
        if segments.first().copied() != Some("manga") {
            return Err(SourceError::NotFound);
        }
        let slug = match segments.get(1).copied() {
            Some("read") => segments.get(2).copied(),
            other => other,
        }
        .filter(|segment| !segment.is_empty())
        .ok_or(SourceError::NotFound)?;
        let stub = SManga {
            url: slug.to_owned(),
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
