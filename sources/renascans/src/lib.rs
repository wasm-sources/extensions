mod dto;
mod filters;
mod markdown;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{GenreDto, MEMO_CHAPTER_ID, MangaDetailsDto, MangaDto, PagesDto, to_upload_path};
use crate::filters::{SearchParams, build_filter_list, parse_filter_changes};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PAGE_SIZE: i32 = 24;
const PREF_SHOW_LOCKED: &str = "pref_show_locked_chapters";

struct ResignedPages {
    chapter_id: String,
    urls: Vec<Url>,
}

pub struct Renascans {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_locked: AtomicBool,
    genres: Mutex<Option<Vec<String>>>,
    resigned: Mutex<Option<ResignedPages>>,
}

impl Renascans {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
            show_locked: AtomicBool::new(false),
            genres: Mutex::new(None),
            resigned: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn api_url(&self, segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build a path for the base url".to_owned()))?
            .extend(["api", "v1"])
            .extend(segments.iter().copied());
        Ok(url)
    }

    fn manga_url_for_slug(&self, slug: &str) -> Result<String, SourceError> {
        let mut url = self.base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build a path for the base url".to_owned()))?
            .extend(["manga", slug]);
        Ok(url.into())
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn xhr_get(&self, url: &Url, referer: &str) -> Request {
        let full_referer = if referer.starts_with("http") {
            referer.to_owned()
        } else {
            format!("{}{referer}", self.config.base_url)
        };
        Request::get(url.to_string()).header("Referer", full_referer)
    }

    async fn search_manga_list(
        &self,
        page: i32,
        query: &str,
        params: &SearchParams,
    ) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_SIZE;
        let mut url = self.api_url(&["manga"])?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("limit", &PAGE_SIZE.to_string());
            pairs.append_pair("offset", &offset.to_string());
            pairs.append_pair("sort", params.sort);
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                pairs.append_pair("q", trimmed);
            }
            if !params.included_genres.is_empty() {
                pairs.append_pair("genres", &params.included_genres.join(","));
            }
            if !params.excluded_genres.is_empty() {
                pairs.append_pair("exclude_genres", &params.excluded_genres.join(","));
            }
            if let Some(availability) = params.availability {
                pairs.append_pair("availability", availability);
            }
            for (key, value) in &params.text_queries {
                pairs.append_pair(key, value);
            }
        }

        let response = self
            .net
            .send(self.xhr_get(&url, "/series"))
            .await?
            .success()?;
        let total = response
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("X-Total-Count"))
            .and_then(|(_, v)| v.parse::<i64>().ok())
            .ok_or_else(|| SourceError::Other("missing X-Total-Count header".to_owned()))?;
        let base = self.base()?;
        let dtos: Vec<MangaDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid manga list json: {error}")))?;
        let mangas: Vec<SManga> = dtos.into_iter().map(|dto| dto.into_smanga(&base)).collect();
        let loaded = i64::from(offset) + i64::try_from(mangas.len()).unwrap_or(0);
        Ok(MangasPage {
            mangas,
            has_next_page: loaded < total,
        })
    }

    async fn get_manga_details(&self, slug: &str) -> Result<MangaDetailsDto, SourceError> {
        let url = self.api_url(&["manga", slug])?;
        let referer = self.manga_url_for_slug(slug)?;
        let response = self
            .net
            .send(self.xhr_get(&url, &referer))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid manga details json: {error}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if !matches!(segments.first().copied(), Some("manga" | "series")) {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let details = self.get_manga_details(slug).await?;
        Ok(Some(details.to_smanga(&base)))
    }

    async fn load_genres(&self) -> Result<Vec<String>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let url = self.api_url(&["genres"])?;
        let response = self
            .net
            .send(self.xhr_get(&url, "/series"))
            .await?
            .success()?;
        let dtos: Vec<GenreDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid genres json: {error}")))?;
        let genres: Vec<String> = dtos.into_iter().map(|g| g.title).collect();
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.show_locked.load(Ordering::Relaxed);
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("Show locked chapters".to_owned()),
            summary: Some(
                "Coin chapters, readable after unlocking them on the site in WebView".to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    fn resolve_image_url(&self, path: &str) -> Result<Url, SourceError> {
        self.base()?
            .join(&to_upload_path(path))
            .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))
    }

    fn is_signed(&self, url: &Url) -> bool {
        let now_secs = (self.now)() / 1000;
        url.query_pairs()
            .find(|(k, _)| k == "exp")
            .and_then(|(_, v)| v.parse::<i64>().ok())
            .is_some_and(|exp| exp > now_secs)
    }

    async fn resigned_page(&self, chapter_id: &str, expired: &Url) -> Result<Url, SourceError> {
        let path = expired.path();
        if let Ok(guard) = self.resigned.lock()
            && let Some(cached) = guard.as_ref()
            && cached.chapter_id == chapter_id
            && let Some(found) = cached
                .urls
                .iter()
                .find(|u| u.path() == path && u.query() != expired.query() && self.is_signed(u))
        {
            return Ok(found.clone());
        }
        let url = self.api_url(&["chapters", chapter_id])?;
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let pages: PagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))?;
        let urls: Vec<Url> = pages
            .content
            .iter()
            .map(|p| self.resolve_image_url(p))
            .collect::<Result<_, _>>()?;
        let matched = urls.iter().find(|u| u.path() == path).cloned();
        if let Ok(mut guard) = self.resigned.lock() {
            *guard = Some(ResignedPages {
                chapter_id: chapter_id.to_owned(),
                urls,
            });
        }
        matched.ok_or_else(|| SourceError::Other(format!("Page not found in chapter {chapter_id}")))
    }
}

fn manga_slug(manga: &SManga) -> &str {
    manga.url.split('#').next().unwrap_or(&manga.url)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Renascans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_manga_list(page, "", &SearchParams::with_sort("popular"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_manga_list(page, "", &SearchParams::with_sort("newest"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let cached = self.cached_genres();
        let params = parse_filter_changes(filters, cached.as_deref());
        self.search_manga_list(page, query, &params).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(build_filter_list(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(build_filter_list(None))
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
            && let PrefValue::Bool(val) = value
        {
            self.show_locked.store(val, Ordering::Relaxed);
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga);
        let details = self.get_manga_details(slug).await?;
        let base = self.base()?;
        let show_locked = self.show_locked.load(Ordering::Relaxed);
        let chapters = details
            .chapters
            .iter()
            .filter(|ch| show_locked || !ch.is_locked)
            .rev()
            .map(|ch| ch.to_schapter(slug))
            .collect();
        Ok(MangaUpdate {
            manga: details.to_smanga(&base),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = match manga {
            Some(m) => Some(self.manga_url_for_slug(manga_slug(m))?),
            None => None,
        };
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(self.chapter_url(ch)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter
            .memo
            .get(MEMO_CHAPTER_ID)
            .and_then(serde_json::Value::as_i64)
            .map(|id| id.to_string())
            .ok_or_else(|| SourceError::Other("Refresh the chapter list".to_owned()))?;
        let chapter_url = self.chapter_url(chapter);
        let url = self.api_url(&["chapters", &chapter_id])?;
        let response = self
            .net
            .send(self.xhr_get(&url, &chapter_url))
            .await?
            .success()?;
        let pages: PagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))?;
        pages
            .content
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let mut image_url = self.resolve_image_url(path)?;
                image_url.set_fragment(Some(&chapter_id));
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(0),
                    url: chapter_url.clone(),
                    image_url: Some(image_url.into()),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw_url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let build_req = |u: String| {
            if page.url.is_empty() {
                Request::get(u)
            } else {
                Request::get(u).header("Referer", page.url.clone())
            }
        };
        let mut response = self.net.send(build_req(raw_url.clone())).await?;
        if response.code == 403
            && let Ok(parsed) = Url::parse(&raw_url)
            && let Some(chapter_id) = parsed.fragment()
        {
            let resigned = self.resigned_page(chapter_id, &parsed).await?;
            response = self.net.send(build_req(resigned.into())).await?;
        }
        let fetched = response.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_legacy_iken_fragment_from_slug() {
        let manga = SManga {
            url: "some-series#12345".to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_slug(&manga), "some-series");
    }

    #[test]
    fn absolute_url_accepts_http_and_https_only() {
        assert!(absolute_url("https://renascans.net/manga/abc").is_some());
        assert!(absolute_url("http://kencomics.com/series/abc").is_some());
        assert!(absolute_url("ftp://renascans.net/manga/abc").is_none());
        assert!(absolute_url("love").is_none());
    }

    #[tokio::test]
    async fn preference_toggle_updates_show_locked() -> Result<(), SourceError> {
        let source = Renascans::new(
            sites::site("renascans").unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        );
        let prefs = source.preferences().await?;
        assert!(matches!(
            prefs.as_slice(),
            [Preference::SwitchPreference {
                current_value: Some(false),
                ..
            }]
        ));
        let updated = source.set_preference(0, PrefValue::Bool(true)).await?;
        assert!(matches!(
            updated.as_slice(),
            [Preference::SwitchPreference {
                current_value: Some(true),
                ..
            }]
        ));
        Ok(())
    }
}
