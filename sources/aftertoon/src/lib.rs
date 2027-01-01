mod dto;
mod markdown;
use ext_common::nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use icu_collator::{Collator, options::CollatorOptions};
use icu_locale_core::locale;
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::sync::mpsc::Sender;
use url::Url;

use dto::{Catalog, CatalogSeries, ChapterPages, JsonLdScript, PopularSeries, Series};

const BASE_URL: &str = "https://aftertoon.com";
const GENRE_CACHE_MS: i64 = 3 * 24 * 60 * 60 * 1000;
const SORTS: &[&str] = &["Son Güncellemeler", "En Yüksek Puan", "Başlık A-Z"];
const STATUSES: &[(&str, Option<&str>)] = &[
    ("Tüm Durumlar", None),
    ("Devam ediyor", Some("ongoing")),
    ("Tamamlandı", Some("completed")),
    ("Ara Verdi", Some("hiatus")),
    ("İptal Edildi", Some("cancelled")),
];

pub struct AfterToon {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    genre_cache: Mutex<GenreCache>,
}

#[derive(Default)]
struct GenreCache {
    genres: Option<Vec<String>>,
    updated_at: i64,
    failures: u8,
}

impl AfterToon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 4_376_691_742_390_318_529,
                name: "AfterToon".to_owned(),
                lang: lang.to_owned(),
                display_name: format!("AfterToon ({})", lang.to_uppercase()),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genre_cache: Mutex::default(),
        }
    }

    async fn rsc_response(&self, path: &str) -> Result<Response, SourceError> {
        self.net
            .send(
                Request::get(rsc_url(path)?)
                    .header("RSC", "1")
                    .header("Accept", "*/*"),
            )
            .await?
            .success()
    }

    async fn get_rsc<T: DeserializeOwned>(
        &self,
        path: &str,
        predicate: impl Fn(&Value) -> bool + Copy,
    ) -> Result<T, SourceError> {
        let response = self.rsc_response(path).await?;
        nextjs::extract(
            response.header("content-type").unwrap_or_default(),
            &response.body,
            predicate,
        )
    }

    async fn catalog(&self) -> Result<Catalog, SourceError> {
        self.get_rsc("/manga", |value| has_keys(value, &["allSeries", "genres"]))
            .await
    }

    async fn search_catalog(
        &self,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let text = query.trim().to_lowercase();
        let genre = if let Some(index) = select_state(filters, 2).checked_sub(1) {
            self.genre_cache
                .lock()
                .await
                .genres
                .as_ref()
                .and_then(|genres| genres.get(index).cloned())
        } else {
            None
        };
        let status = STATUSES
            .get(select_state(filters, 1))
            .and_then(|(_, status)| *status);
        let mut series: Vec<_> = self
            .catalog()
            .await?
            .all_series
            .into_iter()
            .filter(|item| {
                item.title.to_lowercase().contains(&text)
                    && genre.as_ref().is_none_or(|name| item.genres.contains(name))
                    && status.is_none_or(|status| item.status.as_deref() == Some(status))
            })
            .collect();
        match select_state(filters, 0) {
            1 => series.sort_by(|a, b| b.rating.unwrap_or(0.0).total_cmp(&a.rating.unwrap_or(0.0))),
            2 => sort_titles(&mut series)?,
            _ => {}
        }
        Ok(list(series.into_iter().map(CatalogSeries::into_manga)))
    }

    async fn search_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        if !matches!(url.host_str(), Some("aftertoon.com" | "www.aftertoon.com")) {
            return Ok(list([]));
        }
        let segments: Vec<_> = url
            .path_segments()
            .into_iter()
            .flatten()
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy())
            .collect();
        let nonempty: Vec<_> = segments
            .iter()
            .map(AsRef::as_ref)
            .filter(|segment: &&str| !segment.is_empty())
            .collect();
        match nonempty.as_slice() {
            ["manga"] => {
                let query = url
                    .query_pairs()
                    .find(|(key, _)| key == "q")
                    .map(|(_, value)| value);
                self.search_catalog(query.as_deref().unwrap_or_default(), &[])
                    .await
            }
            ["tur", rest @ ..] => {
                let catalog = self.catalog().await?;
                let genre = catalog
                    .genres
                    .iter()
                    .find(|genre| Some(genre.slug.as_str()) == rest.first().copied());
                Ok(list(
                    catalog
                        .all_series
                        .into_iter()
                        .filter(|item| genre.is_some_and(|genre| item.genres.contains(&genre.name)))
                        .map(CatalogSeries::into_manga),
                ))
            }
            _ => {
                if let [segment, slug, ..] = segments.as_slice()
                    && segment == "manga"
                    && !slug.is_empty()
                {
                    let manga = SManga {
                        url: format!("/manga/{slug}"),
                        ..SManga::default()
                    };
                    let update = self.manga_update(manga, Vec::new(), true, false).await?;
                    return Ok(list([update.manga]));
                }
                Ok(list([]))
            }
        }
    }

    async fn status(&self, manga: &SManga, fetch_details: bool) -> Result<i32, SourceError> {
        if !fetch_details {
            return Ok(manga.status);
        }
        let slug = manga.url.rsplit('/').next().unwrap_or_default();
        let status = self
            .catalog()
            .await?
            .all_series
            .into_iter()
            .find(|item| item.slug == slug)
            .and_then(|item| item.status);
        Ok(match status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("cancelled") => 5,
            Some("hiatus") => 6,
            _ => 0,
        })
    }

    async fn series(&self, path: &str) -> Result<(Series, Option<String>), SourceError> {
        let body = self.rsc_response(path).await?.text();
        let flight = nextjs::Flight::parse(&body);
        let series = flight
            .extract(|value| has_keys(value, &["slug", "title", "chapters", "genres"]))
            .ok_or_else(nextjs::missing_payload)?;
        let script = flight.extract::<JsonLdScript, _>(|value| {
            value
                .get("__html")
                .and_then(Value::as_str)
                .is_some_and(|html| html.contains("ComicSeries"))
        });
        let author = script
            .as_ref()
            .map(JsonLdScript::author)
            .transpose()
            .map_err(|error| SourceError::Other(error.to_string()))?
            .flatten();
        Ok((series, author))
    }

    async fn cached_genres(&self) -> Option<Vec<String>> {
        let mut cache = self.genre_cache.lock().await;
        let genres = cache.genres.clone();
        let stale = (self.now)().saturating_sub(cache.updated_at) > GENRE_CACHE_MS;
        if (genres.is_none() || stale) && cache.failures < 3 {
            match self.catalog().await {
                Ok(catalog) => {
                    cache.genres =
                        Some(catalog.genres.into_iter().map(|genre| genre.name).collect());
                    cache.updated_at = (self.now)();
                    cache.failures = 0;
                }
                Err(_) => cache.failures += 1,
            }
        }
        genres
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn sort_titles(series: &mut [CatalogSeries]) -> Result<(), SourceError> {
    let collator = Collator::try_new(locale!("tr").into(), CollatorOptions::default())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    series.sort_by(|a, b| collator.compare(&a.title, &b.title));
    Ok(())
}

fn rsc_url(path: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .and_then(|base| base.join(path))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let query = url
        .query()
        .map_or_else(|| "_rsc".to_owned(), |query| format!("{query}&_rsc"));
    url.set_query(Some(&query));
    Ok(url.into())
}

fn has_keys(value: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|key| value.get(*key).is_some())
}

fn list(mangas: impl IntoIterator<Item = SManga>) -> MangasPage {
    MangasPage {
        mangas: mangas.into_iter().collect(),
        has_next_page: false,
    }
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position && change.select_state.is_some())
        .and_then(|change| usize::try_from(change.select_state?).ok())
        .unwrap_or_default()
}

fn select(name: &str, values: impl IntoIterator<Item = String>) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.into_iter().collect(),
        default: 0,
    }
}

#[async_trait]
impl Source for AfterToon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            select("Sırala", SORTS.iter().map(|label| (*label).to_owned())),
            select(
                "Durum",
                STATUSES.iter().map(|(label, _)| (*label).to_owned()),
            ),
        ];
        if let Some(genres) = self.cached_genres().await {
            filters.push(select(
                "Tür",
                std::iter::once("Tüm Türler".to_owned()).chain(genres),
            ));
        } else {
            filters.extend([
                Filter::Header {
                    name: "Türleri yüklemek için 'Sıfırla'ya dokunun".to_owned(),
                },
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: "Tap 'Reset' to load filters".to_owned(),
                },
            ]);
        }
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
        let mut items: Vec<PopularSeries> = self
            .get_rsc("/", |value| {
                value
                    .as_array()
                    .and_then(|items| items.first())
                    .is_some_and(|item| has_keys(item, &["slug", "title", "viewCount"]))
            })
            .await?;
        items.sort_by_key(|item| std::cmp::Reverse(item.view_count));
        Ok(list(items.into_iter().map(PopularSeries::into_manga)))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(list(
            self.catalog()
                .await?
                .all_series
                .into_iter()
                .map(CatalogSeries::into_manga),
        ))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.search_url(&url).await;
        }
        self.search_catalog(query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()));
        }
        let ((series, author), status) =
            tokio::try_join!(self.series(&manga.url), self.status(&manga, fetch_details))?;
        let (manga, chapters) = series.into_parts(author, status);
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut data: ChapterPages = self
            .get_rsc(&chapter.url, |value| has_keys(value, &["pages"]))
            .await?;
        data.pages.sort_by_key(|page| page.page_number);
        Ok(data
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or_else(nextjs::missing_payload)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_bare_rsc_parameter_before_the_fragment() {
        assert_eq!(
            rsc_url("/manga?tag=A%20B#cover").unwrap(),
            "https://aftertoon.com/manga?tag=A%20B&_rsc#cover"
        );
        assert_eq!(rsc_url("/").unwrap(), "https://aftertoon.com/?_rsc");
    }
}
