use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex, mpsc::Sender};
use url::Url;

use crate::dto::{BookData, EpisodeData, LabelData, Listing, RankingData, ViewerData};
use crate::filters::FilterCache;

mod dto;
mod filters;
mod image;

#[cfg(target_arch = "wasm32")]
mod wasm;

const BASE: &str = "https://ynjn.jp";
const API: &str = "https://webapi.ynjn.jp";
const QUERY_COMPONENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'!')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'~');

pub struct Ynjn {
    net: Net,
    info: SourceInfo,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    latest_feature: Mutex<Option<(NaiveDate, i32)>>,
    filters: Mutex<FilterCache>,
    hide_locked: AtomicBool,
}

impl Ynjn {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: 3_322_701_627_784_242_064,
                name: "Young Jump+".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Young Jump+ ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            now,
            latest_feature: Mutex::new(None),
            filters: Mutex::new(FilterCache::default()),
            hide_locked: AtomicBool::new(true),
        }
    }

    async fn get<T: DeserializeOwned>(
        &self,
        url: &str,
        ensure_success: bool,
    ) -> Result<T, SourceError> {
        let url = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .net
            .send(
                Request::get(url.to_string())
                    .header("Referer", format!("{BASE}/"))
                    .header("Origin", BASE)
                    .header("Accept", "*/*")
                    .header("Cache-Control", "max-age=600"),
            )
            .await?;
        let response = if ensure_success {
            response.success()?
        } else {
            response
        };
        let result: dto::Envelope<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(result.data)
    }

    async fn feature_id(&self) -> Result<i32, SourceError> {
        let today = jst_date((self.now)())?;
        let mut cached = self.latest_feature.lock().await;
        if let Some((day, id)) = *cached
            && day == today
        {
            return Ok(id);
        }
        let listing: Listing = self
            .get(
                &format!("{API}/title/feature?displayLocation=TOP_PAGE_RENSAI"),
                true,
            )
            .await?;
        let id = listing.info.ok_or_else(null_data)?.id;
        *cached = Some((today, id));
        drop(cached);
        Ok(id)
    }

    async fn update_labels(&self, cache: &mut FilterCache) {
        let now = (self.now)();
        if cache.should_refresh(now) {
            match self.get::<LabelData>(&format!("{API}/labels"), true).await {
                Ok(data) => cache.store(data.labels, now),
                Err(_) => cache.record_failure(),
            }
        }
    }

    async fn search_by_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let manga = if let Some(id) = title_id_from_url(url) {
            let result: BookData = self.get(&format!("{API}/book/{id}"), false).await?;
            result.book.map(dto::Book::into_details)
        } else {
            None
        };
        Ok(MangasPage {
            mangas: manga.into_iter().collect(),
            has_next_page: false,
        })
    }

    async fn details(&self, manga: SManga, fetch: bool) -> Result<SManga, SourceError> {
        if !fetch {
            return Ok(SManga {
                initialized: true,
                ..manga
            });
        }
        let result: BookData = self.get(&format!("{API}/book/{}", manga.url), true).await?;
        Ok(result.book.ok_or_else(null_data)?.into_details())
    }

    async fn chapters(
        &self,
        id: &str,
        chapters: Vec<SChapter>,
        fetch: bool,
    ) -> Result<Vec<SChapter>, SourceError> {
        if !fetch {
            return Ok(chapters);
        }
        let hide_locked = self.hide_locked.load(Ordering::Relaxed);
        let result: EpisodeData = self
            .get(&format!("{API}/title/{id}/episode?isGetAll=true"), true)
            .await?;
        Ok(result
            .episodes
            .into_iter()
            .rev()
            .filter(|episode| !hide_locked || !episode.is_locked())
            .map(|episode| episode.into_chapter(id))
            .collect())
    }

    async fn fetch_file(&self, url: &str) -> Result<Response, SourceError> {
        self.net
            .send(
                Request::get(url)
                    .header("Referer", format!("{BASE}/"))
                    .header(
                        "Accept",
                        "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
                    ),
            )
            .await?
            .success()
    }

    fn preferences_snapshot(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some("hide_locked".to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked.load(Ordering::Relaxed)),
            default: true,
        }]
    }
}

fn null_data() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn jst_date(now: i64) -> Result<NaiveDate, SourceError> {
    chrono::DateTime::from_timestamp_millis(now)
        .and_then(|date| date.checked_add_signed(chrono::TimeDelta::hours(9)))
        .map(|date| date.date_naive())
        .ok_or_else(|| SourceError::Other("invalid current time".to_owned()))
}

fn title_id_from_url(url: &Url) -> Option<i32> {
    if url.host_str() != Some("ynjn.jp") {
        return None;
    }
    let mut segments = url.path_segments()?;
    let route = percent_decode_str(segments.next()?).decode_utf8().ok()?;
    if !matches!(route.as_ref(), "title" | "viewer") {
        return None;
    }
    percent_decode_str(segments.next()?)
        .decode_utf8()
        .ok()?
        .parse()
        .ok()
}

fn title_id(chapter: &SChapter) -> Result<&str, SourceError> {
    chapter
        .memo
        .get("titleId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(null_data)
}

fn category_url(kind: &str, parameter: &str, value: &str, page: i32) -> String {
    let value = utf8_percent_encode(value, QUERY_COMPONENT);
    format!(
        "{API}/title/category/{kind}?{parameter}={value}&page={page}&sort=TITLE_SORT_POPULARITY"
    )
}

#[async_trait]
impl Source for Ynjn {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut cache = self.filters.lock().await;
        let filters = cache.display();
        self.update_labels(&mut cache).await;
        drop(cache);
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_snapshot())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Bool(value)) = (position, value) {
            self.hide_locked.store(value, Ordering::Relaxed);
        }
        Ok(self.preferences_snapshot())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let result: RankingData = self
            .get(
                &format!("{API}/title/ranking?id=1742&type=LIST&rankingType=RANKING"),
                true,
            )
            .await?;
        Ok(MangasPage {
            mangas: result
                .ranking
                .titles
                .into_iter()
                .map(|entry| entry.title.into_manga())
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let id = self.feature_id().await?;
        let result: Listing = self
            .get(&format!("{API}/title/feature?id={id}&page={page}"), true)
            .await?;
        let has_next_page = result.has_next == Some(true);
        Ok(result.into_page(has_next_page))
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
            return self.search_by_url(&url).await;
        }
        let url = if query.trim().is_empty() {
            let index = filters
                .iter()
                .filter(|change| change.position == 0)
                .filter_map(|change| change.select_state)
                .next_back()
                .unwrap_or(0);
            let mut cache = self.filters.lock().await;
            if !cache.has_displayed() {
                self.update_labels(&mut cache).await;
            }
            let (kind, id) = cache.selection(index)?;
            drop(cache);
            category_url(kind, "id", &id, page)
        } else {
            category_url("TEXT", "text", query, page)
        };
        let result: Listing = self.get(&url, true).await?;
        let count = i64::try_from(result.titles.len()).unwrap_or(i64::MAX);
        let has_next_page = (i64::from(page) - 1) * 12 + count < i64::from(result.total_count);
        Ok(result.into_page(has_next_page))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()));
        }
        let id = manga.url.clone();
        let (manga, chapters) = tokio::try_join!(
            self.details(manga, fetch_details),
            self.chapters(&id, chapters, fetch_chapters),
        )?;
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
        let manga_url = manga.map(|manga| format!("{BASE}/title/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                title_id(chapter).map(|id| Some(format!("{BASE}/viewer/{id}/{}", chapter.url)))
            })
            .collect::<Result<_, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let title = utf8_percent_encode(title_id(chapter)?, QUERY_COMPONENT);
        let episode = utf8_percent_encode(&chapter.url, QUERY_COMPONENT);
        let result: ViewerData = self
            .get(
                &format!("{API}/viewer?titleId={title}&episodeId={episode}"),
                true,
            )
            .await?;
        Ok(result.into_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let (request_url, scramble) = image::split_url(&url);
        let response = self.fetch_file(request_url).await?;
        let fetched = if scramble {
            Fetched {
                content_type: "image/jpeg".to_owned(),
                body: image::decode(&response.body)?,
            }
        } else {
            response.into_fetched()
        };
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.fetch_file(url).await?.into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_a_new_feature_day_at_midnight_in_japan() {
        let date = NaiveDate::from_ymd_opt(1970, 1, 2).unwrap();
        assert_eq!(jst_date(54_000_000).unwrap(), date);
        assert_eq!(jst_date(53_999_999).unwrap(), date.pred_opt().unwrap());
    }

    #[test]
    fn encodes_keyword_query_without_trimming_it() {
        let request = category_url("TEXT", "text", " 猫 + 犬 ", 3);
        assert!(request.ends_with(
            "/TEXT?text=%20%E7%8C%AB%20%2B%20%E7%8A%AC%20&page=3&sort=TITLE_SORT_POPULARITY"
        ));
    }

    #[test]
    fn viewer_link_uses_title_id_and_rejects_other_hosts() {
        let url = Url::parse(&format!("{BASE}/viewer/%31%32/456")).unwrap();
        assert_eq!(title_id_from_url(&url), Some(12));
        let url = Url::parse("https://example.com/viewer/12/456").unwrap();
        assert_eq!(title_id_from_url(&url), None);
    }
}
