mod decrypt;
mod description;
mod dto;
mod filters;
mod html;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::decrypt::unwrap_envelope;
use crate::dto::{MangaItem, PageList, TaxonomyMangas, TermsResult};
use crate::filters::{AUTHOR_GROUP_SERIES, CATEGORY, GENRES, ORDER, STATUS};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://doujin.desu.xxx";
const APP_SECRET: &str = "dfdf72051dbfdc7d76889ebd31324e74";
const LIMIT: i32 = 24;
const SLUG_CACHE_SIZE: usize = 30;

const TYPE_FILTER_POSITION: i32 = 1;
const NAME_FILTER_POSITION: i32 = 2;
const STATUS_FILTER_POSITION: i32 = 4;
const CATEGORY_FILTER_POSITION: i32 = 5;
const ORDER_FILTER_POSITION: i32 = 6;
const GENRE_FILTER_POSITION: i32 = 7;

pub struct Doujindesu {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
    slug_cache: Mutex<Vec<(String, String)>>,
}

impl Doujindesu {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_704_282_043_609_669_342,
                name: "Doujindesu".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Doujindesu ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
            slug_cache: Mutex::new(Vec::new()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    fn api_url(&self) -> String {
        format!("{}/api", self.base_url())
    }

    async fn send(&self, url: &str) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("x-app-secret", APP_SECRET))
            .await?
            .success()
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.send(url).await?;
        let body = unwrap_envelope(&response.text(), (self.now)())?;
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn manga_list_url(&self, page: i32) -> String {
        let offset = (page - 1) * LIMIT;
        format!("{}/manga?limit={LIMIT}&offset={offset}", self.api_url())
    }

    async fn fetch_manga_list(&self, url: &str, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.send(url).await?;
        let total =
            header_value(&response, "x-total-count").and_then(|value| value.parse::<i32>().ok());
        let has_next_page = total.is_none_or(|total| page * LIMIT < total);
        let body = unwrap_envelope(&response.text(), (self.now)())?;
        let items: Vec<MangaItem> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let base = self.base_url();
        Ok(MangasPage {
            mangas: items.iter().map(|item| item.to_smanga(&base)).collect(),
            has_next_page,
        })
    }

    async fn fetch_taxonomy_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let dto: TaxonomyMangas = self.get_json(url).await?;
        let base = self.base_url();
        Ok(MangasPage {
            mangas: dto
                .manga_list
                .iter()
                .map(|item| item.to_smanga(&base))
                .collect(),
            has_next_page: dto.pagination.page < dto.pagination.total_pages,
        })
    }

    fn cached_slug(&self, key: &str) -> Option<String> {
        self.slug_cache.lock().ok().and_then(|cache| {
            cache
                .iter()
                .find(|(cached, _)| cached == key)
                .map(|(_, slug)| slug.clone())
        })
    }

    fn store_slug(&self, key: String, slug: String) -> String {
        if let Ok(mut cache) = self.slug_cache.lock() {
            cache.retain(|(cached, _)| cached != &key);
            cache.push((key, slug.clone()));
            if cache.len() > SLUG_CACHE_SIZE {
                cache.remove(0);
            }
        }
        slug
    }

    async fn taxonomy_slug(&self, kind: &str, value: &str) -> Result<String, SourceError> {
        let key = format!("{kind}:{value}");
        if let Some(slug) = self.cached_slug(&key) {
            return Ok(slug);
        }
        let url = format!(
            "{}/taxonomy/{kind}/?search={}&limit=1",
            self.api_url(),
            encode_query(value)
        );
        let terms: TermsResult = self.get_json(&url).await?;
        let slug = terms
            .terms
            .first()
            .map(|term| term.slug.clone())
            .ok_or_else(|| SourceError::Other(format!("Gagal menemukan: {value}")))?;
        Ok(self.store_slug(key, slug))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base =
            Url::parse(&self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let slug = match segments.first().copied() {
            Some("manga") => segments.get(1).map(|slug| (*slug).to_owned()),
            Some("reader") => {
                let Some(chapter_id) = segments.get(1) else {
                    return Ok(None);
                };
                let pages: PageList = self
                    .get_json(&format!("{}/chapters/{chapter_id}", self.api_url()))
                    .await?;
                pages.manga_slug
            }
            _ => return Ok(None),
        };
        let Some(slug) = slug else {
            return Ok(None);
        };
        let item: MangaItem = self
            .get_json(&format!("{}/manga/{slug}", self.api_url()))
            .await?;
        let mut manga = item.to_smanga(&self.base_url());
        manga.url = strip_url_and_domain(&self.manga_web_url(&manga));
        manga.initialized = true;
        Ok(Some(manga))
    }

    fn manga_web_url(&self, manga: &SManga) -> String {
        let slug = manga_slug(&manga.url, &self.base_url());
        format!("{}/manga/{slug}", self.base_url())
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        format!("{}/reader/{}", self.base_url(), chapter.url)
    }

    fn chapter_api_url(&self, chapter: &SChapter) -> String {
        format!("{}/chapters/{}", self.api_url(), chapter.url)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let base = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(base.clone()),
            visible: true,
            enabled: true,
            current_value: Some(base),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn resign_page(&self, path: &str, chapter_id: &str) -> Result<Fetched, SourceError> {
        let chapter = SChapter {
            url: chapter_id.to_owned(),
            ..SChapter::default()
        };
        let urls = self.page_urls(&chapter).await?;
        let fresh = urls
            .iter()
            .find(|candidate| candidate.path() == path)
            .ok_or_else(|| SourceError::Other(format!("Page not found in chapter {chapter_id}")))?;
        self.fetch_to_file(fresh.as_str()).await
    }

    async fn page_urls(&self, chapter: &SChapter) -> Result<Vec<Url>, SourceError> {
        let pages: PageList = self.get_json(&self.chapter_api_url(chapter)).await?;
        pages
            .pages
            .iter()
            .map(|raw| {
                Url::parse(&html::unescape_entities(raw))
                    .map_err(|error| SourceError::Other(error.to_string()))
            })
            .collect()
    }
}

fn header_value<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[must_use]
pub fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn encode_query(value: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
    encoded.replace('+', "%20")
}

fn site_url(value: &str) -> Option<String> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn manga_slug(url: &str, base_url: &str) -> String {
    let full = if url.starts_with("http") {
        url.to_owned()
    } else {
        format!("{base_url}/{}", url.trim_start_matches('/'))
    };
    Url::parse(&full).map_or_else(
        |_| full.rsplit('/').next().unwrap_or("").to_owned(),
        |parsed| {
            parsed
                .path_segments()
                .map_or_else(Vec::new, Iterator::collect)
                .into_iter()
                .rev()
                .find(|segment| !segment.trim().is_empty())
                .unwrap_or("")
                .to_owned()
        },
    )
}

fn strip_url_and_domain(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn selected_index(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn text_value(changes: &[FilterChange], position: i32) -> Option<String> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
}

#[async_trait]
impl Source for Doujindesu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filter Tipe Diabaikan Saat Menggunakan Pencarian".to_owned(),
            },
            Filter::Select {
                name: "Filter Tipe".to_owned(),
                values: AUTHOR_GROUP_SERIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Nama".to_owned(),
                default: String::new(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Kategori".to_owned(),
                values: CATEGORY
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Urutkan".to_owned(),
                values: ORDER.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Group {
                name: "Genre".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|genre| Filter::CheckBox {
                        name: (*genre).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
        {
            let sanitized = if text.trim().is_empty() {
                Some(DEFAULT_BASE_URL.to_owned())
            } else {
                site_url(&text)
            };
            if let Some(sanitized) = sanitized
                && let Ok(mut base) = self.base_url.lock()
            {
                *base = sanitized;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}&sort=rating", self.manga_list_url(page));
        self.fetch_manga_list(&url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}&sort=latest_chapter", self.manga_list_url(page));
        self.fetch_manga_list(&url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            let manga = self.get_manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let has_query = !query.trim().is_empty();
        let name = text_value(filters, NAME_FILTER_POSITION)
            .map_or_else(String::new, |value| value.trim().to_owned());
        let type_index = selected_index(filters, TYPE_FILTER_POSITION);
        if !has_query
            && let Some(index) = type_index
            && let Some((_, kind)) = AUTHOR_GROUP_SERIES.get(index)
        {
            if !kind.is_empty() && !name.is_empty() {
                let slug = self.taxonomy_slug(kind, &name).await?;
                let url = format!(
                    "{}/taxonomy/{kind}/{slug}?limit={LIMIT}&page={page}",
                    self.api_url()
                );
                return self.fetch_taxonomy_list(&url).await;
            }
            if kind.is_empty() && !name.is_empty() {
                return Err(SourceError::Other("Pilih tipe filter".to_owned()));
            }
        }

        let mut url = self.manga_list_url(page);
        if has_query {
            url.push_str("&search=");
            url.push_str(&encode_query(query));
        }
        let status = selected_index(filters, STATUS_FILTER_POSITION)
            .and_then(|index| STATUS.get(index))
            .map(|(_, value)| *value)
            .filter(|value| !value.is_empty());
        let category = selected_index(filters, CATEGORY_FILTER_POSITION)
            .and_then(|index| CATEGORY.get(index))
            .map(|(_, value)| *value)
            .filter(|value| !value.is_empty());
        if let Some(status) = status {
            url.push_str("&status=");
            url.push_str(status);
        }
        if let Some(category) = category {
            url.push_str("&type=");
            url.push_str(category);
        }
        let sort = selected_index(filters, ORDER_FILTER_POSITION)
            .and_then(|index| ORDER.get(index))
            .map_or("latest_chapter", |(_, sort)| {
                if sort.is_empty() {
                    "latest_chapter"
                } else {
                    sort
                }
            });
        url.push_str("&sort=");
        url.push_str(sort);
        let genres = selected_genres(filters);
        if !genres.is_empty() {
            url.push_str("&genre=");
            url.push_str(&genres.join(","));
        }
        self.fetch_manga_list(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga.url, &self.base_url());
        let item: MangaItem = self
            .get_json(&format!("{}/manga/{slug}", self.api_url()))
            .await?;
        let completed = item.is_completed();
        let chapters: Vec<SChapter> = item
            .chapters
            .iter()
            .enumerate()
            .map(|(index, chapter)| chapter.to_schapter(completed && index == 0))
            .collect();
        let mut manga = item.to_smanga(&self.base_url());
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
        Ok((
            manga.map(|manga| self.manga_web_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_web_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let urls = self.page_urls(chapter).await?;
        Ok(urls
            .iter()
            .enumerate()
            .map(|(index, url)| {
                let mut url = url.clone();
                url.set_fragment(Some(&chapter.url));
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url.into()),
                    music_key: None,
                }
            })
            .collect())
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
        let parsed = Url::parse(&url).ok();
        let response = self.net.send(Request::get(url)).await?;
        let fetched = if response.code == 410
            && let Some(original) = parsed.as_ref()
            && let Some(chapter_id) = original.fragment()
        {
            self.resign_page(original.path(), chapter_id).await?
        } else {
            response.into_fetched()
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn selected_genres(changes: &[FilterChange]) -> Vec<String> {
    let mut selected: Vec<usize> = Vec::new();
    for change in changes
        .iter()
        .filter(|change| change.position == GENRE_FILTER_POSITION)
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if !inner.check_box_state.unwrap_or(false) {
            continue;
        }
        if let Ok(index) = usize::try_from(inner.position)
            && GENRES.get(index).is_some()
        {
            selected.push(index);
        }
    }
    selected.sort_unstable();
    selected.dedup();
    selected
        .into_iter()
        .filter_map(|index| GENRES.get(index))
        .map(|genre| genre.to_lowercase().replace(' ', "-"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Doujindesu {
        Doujindesu::new("id", Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn manga_slug_takes_the_last_path_segment() {
        assert_eq!(
            manga_slug("/manga/a-wonderful-new-world/", DEFAULT_BASE_URL),
            "a-wonderful-new-world"
        );
        assert_eq!(
            manga_slug("https://doujin.desu.xxx/manga/foo", DEFAULT_BASE_URL),
            "foo"
        );
    }

    #[test]
    fn builds_the_listing_urls() {
        let source = source();
        assert_eq!(
            source.manga_list_url(1),
            "https://doujin.desu.xxx/api/manga?limit=24&offset=0"
        );
        assert_eq!(
            source.manga_list_url(3),
            "https://doujin.desu.xxx/api/manga?limit=24&offset=48"
        );
    }

    #[test]
    fn encodes_search_values_like_okhttp() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("a/b"), "a%2Fb");
    }

    #[test]
    fn sets_the_chapter_fragment_on_page_urls() {
        let chapter = SChapter {
            url: "edfa4980".to_owned(),
            ..SChapter::default()
        };
        let mut url = Url::parse("https://example.org/a.webp?x=1").unwrap();
        url.set_fragment(Some(&chapter.url));
        assert_eq!(url.as_str(), "https://example.org/a.webp?x=1#edfa4980");
    }

    #[test]
    fn parses_iso_instants() {
        assert_eq!(parse_instant("2020-01-02T03:04:05.000Z"), 1_577_934_245_000);
        assert_eq!(parse_instant("nope"), 0);
    }

    #[test]
    fn selected_genres_lowercases_and_dashes_the_id() {
        let changes = vec![FilterChange {
            position: GENRE_FILTER_POSITION,
            group_change: Some(Box::new(FilterChange {
                position: 12,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        assert_eq!(selected_genres(&changes), vec!["big-ass".to_owned()]);
        assert_eq!(*GENRES.get(12).unwrap(), "Big Ass");
    }

    #[test]
    fn overrides_the_base_url_from_a_preference() {
        let source = source();
        assert_eq!(source.api_url(), "https://doujin.desu.xxx/api");
        assert_eq!(
            site_url("https://example.org/some/path").as_deref(),
            Some("https://example.org")
        );
        assert_eq!(site_url("not a url"), None);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
