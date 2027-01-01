mod dto;
mod filters;
mod markdown;
mod prefs;
mod request;

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use futures_util::future::{try_join, try_join_all};
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Chapter, Data, Details, Items, Manga, Pages, Tags, Volume};
use crate::prefs::Preferences;
use crate::request::{api_url, signed_url};

const BASE_URL: &str = "https://mangafire.to";
const REFERER: &str = "https://mangafire.to/";
const AUTHOR_CACHE_SIZE: usize = 20;

pub struct Mangafire {
    info: SourceInfo,
    language: String,
    net: Net,
    prefs: Mutex<Preferences>,
    authors: Mutex<VecDeque<(String, i32)>>,
    recent_requests: Mutex<VecDeque<Instant>>,
    updates_in_flight: Mutex<HashSet<String>>,
}

impl Mangafire {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let (id, language) = match lang {
            "en" => (6_084_907_896_154_116_083, lang),
            "es" => (8_098_539_940_032_331_958, lang),
            "es-419" => (3_849_324_770_075_062_403, "es-la"),
            "fr" => (6_228_021_941_803_932_286, lang),
            "ja" => (524_110_931_382_140_732, lang),
            "pt" => (758_400_875_161_895_515, lang),
            "pt-BR" => (7_842_137_233_968_841_729, "pt-br"),
            _ => (0, lang),
        };
        Self {
            info: SourceInfo {
                id,
                name: "MangaFire".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaFire ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            language: language.to_owned(),
            net,
            prefs: Mutex::new(Preferences::default()),
            authors: Mutex::new(VecDeque::new()),
            recent_requests: Mutex::new(VecDeque::new()),
            updates_in_flight: Mutex::new(HashSet::new()),
        }
    }

    fn preferences_snapshot(&self) -> Preferences {
        self.prefs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn request_wait(&self) -> Option<Duration> {
        let mut recent = self
            .recent_requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        let window = Duration::from_secs(1);
        recent.retain(|time| now.duration_since(*time) < window);
        if recent.len() < 2 {
            recent.push_back(now);
            None
        } else {
            recent
                .front()
                .map(|time| window.saturating_sub(now.duration_since(*time)))
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_))
            && Url::parse(&request.url).is_ok_and(|url| url.host_str() == Some("mangafire.to"))
        {
            while let Some(wait) = self.request_wait() {
                #[cfg(target_arch = "wasm32")]
                std::thread::sleep(wait);
                #[cfg(not(target_arch = "wasm32"))]
                tokio::time::sleep(wait).await;
            }
        }
        self.net.send(request).await
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        params: Vec<(&str, String)>,
    ) -> Result<T, SourceError> {
        let url = match self.net {
            Net::Tape(_) => api_url(path, &params),
            Net::Host(_) => signed_url(path, params)?,
        };
        let response = self
            .send(
                Request::get(url)
                    .header("Accept", "application/json")
                    .header("Referer", REFERER)
                    .header("Sec-Fetch-Dest", "empty")
                    .header("Sec-Fetch-Mode", "cors")
                    .header("Sec-Fetch-Site", "same-origin"),
            )
            .await?;
        if response.code == 403
            && serde_json::from_slice::<Value>(&response.body).is_ok_and(|value| {
                value.get("error").and_then(Value::as_str) == Some("captcha_required")
            })
        {
            let message = if self.preferences_snapshot().solve_captcha {
                "Failed to solve shape-selecting captcha. Open in WebView to solve manually."
            } else {
                "Shape-selecting captcha detected. Open in WebView to solve manually or turn on the setting to solve automatically."
            };
            return Err(SourceError::Other(message.to_owned()));
        }
        let response = response.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn listing_params(&self, page: i32) -> [(&'static str, String); 3] {
        [
            ("languages[]", self.language.clone()),
            ("page", page.to_string()),
            ("limit", "50".to_owned()),
        ]
    }

    async fn titles(&self, params: Vec<(&str, String)>) -> Result<MangasPage, SourceError> {
        let response: Items<Manga> = self.get("/titles", params).await?;
        Ok(response.into_page())
    }

    async fn browse(&self, page: i32, order: &'static str) -> Result<MangasPage, SourceError> {
        let mut params = vec![(order, "desc".to_owned())];
        params.extend(self.listing_params(page));
        params.extend(filters::rating_pairs(&self.preferences_snapshot().ratings));
        self.titles(params).await
    }

    async fn author_id(&self, query: &str) -> Result<Option<i32>, SourceError> {
        if let Some((_, id)) = self
            .authors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(key, _)| key == query)
        {
            return Ok(Some(*id));
        }
        let response: Tags = self
            .get("/tags", vec![("keyword", query.to_owned())])
            .await?;
        let id = response
            .data
            .into_iter()
            .find(|tag| matches!(tag.kind.as_str(), "author" | "artist"))
            .map(|tag| tag.id);
        if let Some(id) = id {
            let mut authors = self.authors.lock().unwrap_or_else(PoisonError::into_inner);
            if !authors.iter().any(|(key, _)| key == query) {
                authors.push_back((query.to_owned(), id));
                if authors.len() > AUTHOR_CACHE_SIZE {
                    authors.pop_front();
                }
            }
        }
        Ok(id)
    }

    async fn details(&self, hid: &str) -> Result<SManga, SourceError> {
        let response: Data<Details> = self.get(&format!("/titles/{hid}"), Vec::new()).await?;
        Ok(response.data.into_manga())
    }

    async fn chapter_batch(&self, hid: &str, page: i32) -> Result<Items<Chapter>, SourceError> {
        self.get(
            &format!("/titles/{hid}/chapters"),
            vec![
                ("language", self.language.clone()),
                ("sort", "number".to_owned()),
                ("order", "desc".to_owned()),
                ("page", page.to_string()),
                ("limit", "200".to_owned()),
            ],
        )
        .await
    }

    async fn chapters(&self, hid: &str, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
        let prefs = self.preferences_snapshot().chapters;
        if prefs.volumes {
            let response: Items<Volume> = self
                .get(&format!("/titles/{hid}/volumes"), Vec::new())
                .await?;
            let volumes: Vec<_> = response
                .items
                .into_iter()
                .filter(|volume| volume.language == self.language)
                .map(|volume| volume.into_chapter(manga_url))
                .collect();
            if !volumes.is_empty() {
                return Ok(volumes);
            }
        }
        let first = self.chapter_batch(hid, 1).await?;
        let last = first.meta.map_or(1, |meta| meta.last_page);
        let rest = try_join_all((2..=last).map(|page| self.chapter_batch(hid, page))).await?;
        let mut chapters: Vec<_> = first
            .items
            .into_iter()
            .chain(rest.into_iter().flat_map(|page| page.items))
            .map(|chapter| chapter.into_chapter(manga_url, &self.language))
            .collect();
        if prefs.merge {
            merge_chapters(&mut chapters, prefs.prefer_official);
        }
        Ok(chapters)
    }

    async fn fetch_media(&self, url: &str) -> Result<Fetched, SourceError> {
        let mut request = Request::get(url)
            .header("Accept", "application/json")
            .header("Referer", REFERER)
            .header("Sec-Fetch-Mode", "no-cors")
            .header("Sec-Fetch-Dest", "image");
        if Url::parse(url).is_ok_and(|url| url.host_str() == Some("mangafire.to")) {
            request = request.header("Sec-Fetch-Site", "same-origin");
        } else {
            request = request.header("Sec-Fetch-Site", "cross-site");
        }
        Ok(self.send(request).await?.success()?.into_fetched())
    }
}

fn hid(url: &str) -> &str {
    let url = url.strip_suffix('/').unwrap_or(url);
    let last = url.rsplit('/').next().unwrap_or_default();
    if let Some((_, id)) = last.rsplit_once('.') {
        id
    } else {
        last.split('-').next().unwrap_or_default()
    }
}

struct MangaUpdateGuard<'a> {
    in_flight: &'a Mutex<HashSet<String>>,
    url: &'a str,
}

impl<'a> MangaUpdateGuard<'a> {
    fn acquire(in_flight: &'a Mutex<HashSet<String>>, url: &'a str) -> Result<Self, SourceError> {
        if !in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(url.to_owned())
        {
            return Err(SourceError::Other(
                "getMangaUpdate must not be called concurrently for same manga".to_owned(),
            ));
        }
        Ok(Self { in_flight, url })
    }
}

impl Drop for MangaUpdateGuard<'_> {
    fn drop(&mut self) {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(self.url);
    }
}

fn merge_chapters(chapters: &mut Vec<SChapter>, prefer_official: bool) {
    chapters.sort_by_key(|chapter| {
        (chapter.scanlator.as_deref() == Some("official")) != prefer_official
    });
    let mut seen = HashSet::new();
    chapters.retain(|chapter| seen.insert(chapter.chapter_number.to_bits()));
    chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
}

fn page_path(chapter_url: &str) -> Result<String, SourceError> {
    let url = Url::parse(&format!("{BASE_URL}{chapter_url}"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let segments: Vec<_> = url
        .path_segments()
        .into_iter()
        .flatten()
        .map(|s| percent_decode_str(s).decode_utf8_lossy())
        .collect();
    let last = segments.last().map_or("", |s| s.as_ref());
    if segments.iter().any(|segment| segment == "volume") {
        Ok(format!("/volumes/{last}"))
    } else {
        let id = last
            .split('-')
            .next()
            .and_then(|part| part.parse::<i64>().ok())
            .ok_or_else(|| SourceError::Other("Refresh manga".to_owned()))?;
        Ok(format!("/chapters/{id}"))
    }
}

#[async_trait]
impl Source for Mangafire {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::list(&self.preferences_snapshot().ratings))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_snapshot().list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut prefs = self.prefs.lock().unwrap_or_else(PoisonError::into_inner);
        prefs.set(position, value);
        Ok(prefs.list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "order[views_30d]").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "order[chapter_updated_at]").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut empty = MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        };
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            if url.host_str() == Some("mangafire.to")
                && let Some(slug) = url.path_segments().and_then(|mut segments| segments.nth(1))
            {
                let slug = percent_decode_str(slug).decode_utf8_lossy();
                empty.mangas.push(self.details(hid(&slug)).await?);
            }
            return Ok(empty);
        }

        let author = filters::text_state(changes, 11).trim();
        let author_id = if author.is_empty() {
            None
        } else if let Some(id) = self.author_id(author).await? {
            Some(id)
        } else {
            return Ok(empty);
        };
        let mut params = Vec::new();
        if !query.trim().is_empty() {
            params.push(("keyword", query.trim().to_owned()));
        }
        params.extend(self.listing_params(page));
        if let Some(id) = author_id {
            params.push(("authors[]", id.to_string()));
        }
        filters::search_pairs(&mut params, changes, &self.preferences_snapshot().ratings);
        self.titles(params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()));
        }
        let manga_url = manga.url.clone();
        let _guard = MangaUpdateGuard::acquire(&self.updates_in_flight, &manga_url)?;
        let id = hid(&manga_url);
        let (mut manga, chapters) = try_join(
            async {
                if fetch_details {
                    self.details(id).await
                } else {
                    Ok(manga)
                }
            },
            async {
                if fetch_chapters {
                    self.chapters(id, &manga_url).await
                } else {
                    Ok(chapters)
                }
            },
        )
        .await?;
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: Data<Pages> = self.get(&page_path(&chapter.url)?, Vec::new()).await?;
        Ok(response.data.into_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let result = self.fetch_media(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(result)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_media(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_prefixed_and_legacy_title_ids() {
        assert_eq!(hid("/title/name.XyZ/"), "XyZ");
        assert_eq!(hid("/title/XyZ-name"), "XyZ");
        assert_eq!(hid("XyZ"), "XyZ");
    }

    #[test]
    fn routes_volumes_and_chapters_to_separate_endpoints() {
        assert_eq!(
            page_path("/title/abc-test/volume/50?x=1").unwrap(),
            "/volumes/50"
        );
        assert_eq!(
            page_path("/title/abc-test/%31%32-chapter-9-es").unwrap(),
            "/chapters/12"
        );
        assert!(page_path("/title/abc-test/chapter-9-es").is_err());
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
