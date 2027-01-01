mod dto;
mod html;
mod image;
mod nextjs;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    AccessApiResponse, ApiResponse, EpisodeDetailsApiResponse, SearchApiResponse,
    UserInfoApiResponse, ViewerResponse, parse_ranking,
};
use crate::html::doc_base_url;
use crate::image::{parse_scramble, unscramble_jpeg};
use crate::nextjs::extract_nextjs_response;
use crate::parse::parse_mangas_page;
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const RANKING_PATH: &str = "/ranking/manga";
const SEARCH_PAGE_SIZE: i32 = 24;
const SHOW_LOCKED_PREF_KEY: &str = "pref_show_locked_chapters";
const SHOW_CAMPAIGN_LOCKED_PREF_KEY: &str = "pref_show_campaign_locked_chapters";

const DEFAULT_FILTER_OPTIONS: &[(&str, &str)] = &[
    ("ランキング", RANKING_PATH),
    ("更新順", "/series/list/up"),
    ("新作順", "/series/list/new"),
    ("読み切り", "/category/manga/oneShot"),
    ("完結", "/category/manga/complete"),
    ("月曜日", "/category/manga/day/1"),
    ("火曜日", "/category/manga/day/2"),
    ("水曜日", "/category/manga/day/3"),
    ("木曜日", "/category/manga/day/4"),
    ("金曜日", "/category/manga/day/5"),
    ("土曜日", "/category/manga/day/6"),
    ("日曜日", "/category/manga/day/7"),
    ("その他", "/category/manga/day/8"),
];

pub struct ComiciViewer {
    config: Site,
    info: SourceInfo,
    net: Net,
    show_locked: Mutex<bool>,
    show_campaign_locked: Mutex<bool>,
}

impl ComiciViewer {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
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
            show_locked: Mutex::new(true),
            show_campaign_locked: Mutex::new(true),
        }
    }

    fn api_url(&self) -> String {
        format!("{}/api", self.config.base_url)
    }

    fn filter_options(&self) -> Vec<(&str, &str)> {
        let mut options: Vec<(&str, &str)> = DEFAULT_FILTER_OPTIONS.to_vec();
        for extra in &self.config.extra_filter_options {
            options.push((extra.label.as_str(), extra.path.as_str()));
        }
        options
    }

    fn is_show_locked(&self) -> bool {
        self.show_locked.lock().map_or(true, |guard| *guard)
    }

    fn is_show_campaign_locked(&self) -> bool {
        self.show_campaign_locked
            .lock()
            .map_or(true, |guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![
            Preference::SwitchPreference {
                key: Some(SHOW_LOCKED_PREF_KEY.to_owned()),
                title: Some("Show Locked Chapters".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(self.is_show_locked()),
                default: true,
            },
            Preference::SwitchPreference {
                key: Some(SHOW_CAMPAIGN_LOCKED_PREF_KEY.to_owned()),
                title: Some("Show 'Require Login' Chapters".to_owned()),
                summary: Some("Shows chapters that are free but require login.".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.is_show_campaign_locked()),
                default: true,
            },
        ]
    }

    fn series_api_url(&self, path: &str, series_hash: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/{path}", self.api_url()))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("seriesHash", series_hash)
            .append_pair("episodeFrom", "1")
            .append_pair("episodeTo", "9999");
        Ok(url.into())
    }

    fn search_api_url(&self, query: &str, page: i32) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/search", self.api_url()))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("page", &page.to_string())
            .append_pair("size", &SEARCH_PAGE_SIZE.to_string());
        Ok(url.into())
    }

    fn contents_info_url(
        &self,
        viewer_id: &str,
        content_id: i32,
        member_jwt: Option<&str>,
        page_to: i32,
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/book/contentsInfo", self.api_url()))
            .map_err(|error| SourceError::Other(format!("invalid contentsInfo url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("comici-viewer-id", viewer_id);
            pairs.append_pair("contentId", &content_id.to_string());
            if let Some(jwt) = member_jwt {
                pairs.append_pair("user-id", jwt);
            } else {
                pairs.append_key_only("user-id");
            }
            pairs.append_pair("page-from", "0");
            pairs.append_pair("page-to", &page_to.to_string());
        }
        Ok(url.into())
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn get_mangas_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        parse_mangas_page(&doc, &base)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let hash = manga
            .url
            .split_once("/series/")
            .map_or(manga.url.as_str(), |(_, after)| after);
        format!("{}/series/{hash}", self.config.base_url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}/episodes/{}", self.config.base_url, chapter.url)
    }
}

fn content_type_header(response: &Response) -> &str {
    response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map_or("", |(_, value)| value.as_str())
}

#[async_trait]
impl Source for ComiciViewer {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}{RANKING_PATH}", self.config.base_url);
        let response = self
            .net
            .send(Request::get(url).header("rsc", "1"))
            .await?
            .success()?;
        let content_type = content_type_header(&response).to_owned();
        let body = response.text();
        let matched = extract_nextjs_response(&content_type, &body, &|element| {
            element
                .as_object()
                .and_then(|obj| obj.get("className"))
                .and_then(Value::as_str)
                == Some("series-list mode-ranking")
        })?;
        let mangas = match matched {
            Some(value) => parse_ranking(&value)?,
            None => Vec::new(),
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/series/list/up/{page}", self.config.base_url);
        self.get_mangas_page(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let url = self.search_api_url(query, page)?;
            let response: SearchApiResponse = self.get_json(url).await?;
            let series = response.search_result.series;
            let mangas = series
                .series
                .into_iter()
                .map(dto::SeriesSummary::into_smanga)
                .collect::<Result<Vec<_>, _>>()?;
            let has_next_page = series.total > page.saturating_mul(SEARCH_PAGE_SIZE);
            return Ok(MangasPage {
                mangas,
                has_next_page,
            });
        }

        let selected = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let options = self.filter_options();
        let path = options
            .get(selected)
            .map_or(RANKING_PATH, |(_, path)| *path);
        if path == RANKING_PATH {
            return self.popular(page).await;
        }
        let url = format!("{}{path}/{page}", self.config.base_url);
        self.get_mangas_page(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let values = self
            .filter_options()
            .into_iter()
            .map(|(label, _)| label.to_owned())
            .collect();
        Ok(vec![Filter::Select {
            name: "Filter by".to_owned(),
            values,
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Bool(flag) = value {
            match position {
                0 => {
                    if let Ok(mut guard) = self.show_locked.lock() {
                        *guard = flag;
                    }
                }
                1 => {
                    if let Ok(mut guard) = self.show_campaign_locked.lock() {
                        *guard = flag;
                    }
                }
                _ => {}
            }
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
        let hash = manga
            .url
            .split_once("/series/")
            .map_or(manga.url.as_str(), |(_, after)| after);
        let episodes_url = self.series_api_url("episodes", hash)?;
        let access_url = self.series_api_url("series/access", hash)?;

        let (series_res, access_res) = tokio::join!(
            self.get_json::<ApiResponse>(episodes_url),
            self.get_json::<AccessApiResponse>(access_url),
        );
        let series = series_res?.series;
        let accesses: HashMap<String, _> = access_res?
            .series_access
            .episode_accesses
            .into_iter()
            .map(|access| (access.episode_id.clone(), access))
            .collect();

        let show_locked = self.is_show_locked();
        let show_campaign_locked = self.is_show_campaign_locked();
        let mut chapters: Vec<SChapter> = series
            .episodes
            .iter()
            .filter_map(|episode| {
                let access = accesses.get(&episode.id);
                let visible = match access {
                    None => true,
                    Some(a) if !a.is_locked() => true,
                    Some(a) if a.needs_login() => show_campaign_locked,
                    Some(_) => show_locked,
                };
                visible.then(|| episode.to_schapter(access))
            })
            .collect();
        chapters.reverse();

        Ok(MangaUpdate {
            manga: series.summary.into_smanga()?,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.memo.get("login").and_then(Value::as_bool) == Some(true) {
            return Err(SourceError::Other(
                "This chapter is free but you need to log in via WebView and refresh the entry."
                    .to_owned(),
            ));
        }
        let details_url = format!("{}/episodes/{}", self.api_url(), chapter.url);
        let episode = self
            .get_json::<EpisodeDetailsApiResponse>(details_url)
            .await?
            .episode;
        if episode
            .access
            .as_ref()
            .is_some_and(dto::EpisodeAccess::needs_login)
        {
            return Err(SourceError::Other(
                "This chapter is free, but you need to log in via WebView.".to_owned(),
            ));
        }
        let Some(viewer_id) = episode.viewer_id().map(ToOwned::to_owned) else {
            let pages: Vec<Page> = episode
                .content
                .into_iter()
                .filter_map(|item| (item.r#type == "image").then_some(item.url).flatten())
                .enumerate()
                .map(|(index, url)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                })
                .collect();
            if pages.is_empty() {
                return Err(SourceError::Other(
                    "Log in via WebView and purchase this chapter to read.".to_owned(),
                ));
            }
            return Ok(pages);
        };

        let user_url = format!("{}/user/info", self.api_url());
        let member_jwt = self
            .get_json::<UserInfoApiResponse>(user_url)
            .await
            .ok()
            .and_then(|resp| resp.user.map(|user| user.id));

        let probe_url =
            self.contents_info_url(&viewer_id, episode.content_id, member_jwt.as_deref(), 0)?;
        let total_pages = self
            .get_json::<ViewerResponse>(probe_url)
            .await?
            .total_pages;

        let pages_url = self.contents_info_url(
            &viewer_id,
            episode.content_id,
            member_jwt.as_deref(),
            total_pages,
        )?;
        let pages = self
            .get_json::<ViewerResponse>(pages_url)
            .await?
            .result
            .into_iter()
            .map(|item| Page {
                index: item.sort,
                url: String::new(),
                image_url: Some(format!("{}#scramble={}", item.image_url, item.scramble)),
                music_key: None,
            })
            .collect();
        Ok(pages)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let clean_url = url.split('#').next().unwrap_or(&url);
        let response = self.net.send(Request::get(clean_url)).await?.success()?;
        let fetched = if let Some(tiles) = parse_scramble(&url) {
            let body = unscramble_jpeg(&response.body, &tiles)?;
            Response {
                code: response.code,
                url: response.url,
                headers: vec![("content-type".to_owned(), "image/jpeg".to_owned())],
                body,
            }
            .into_fetched()
        } else {
            response.into_fetched()
        };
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

    fn test_source(stem: &str) -> ComiciViewer {
        ComiciViewer::new(
            sites::site(stem).unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
    }

    #[test]
    fn builds_expected_api_urls() -> Result<(), SourceError> {
        let source = test_source("mangalt");
        assert_eq!(
            source.search_api_url("love", 2)?,
            "https://mangalt.jp/api/search?q=love&page=2&size=24"
        );
        assert_eq!(
            source.series_api_url("episodes", "abc")?,
            "https://mangalt.jp/api/episodes?seriesHash=abc&episodeFrom=1&episodeTo=9999"
        );
        assert_eq!(
            source.contents_info_url("vid", 42, None, 10)?,
            "https://mangalt.jp/api/book/contentsInfo?comici-viewer-id=vid&contentId=42&user-id&page-from=0&page-to=10"
        );
        assert_eq!(
            source.contents_info_url("vid", 42, Some("u1"), 10)?,
            "https://mangalt.jp/api/book/contentsInfo?comici-viewer-id=vid&contentId=42&user-id=u1&page-from=0&page-to=10"
        );
        Ok(())
    }

    #[tokio::test]
    async fn younganimal_includes_extra_filter_option() -> Result<(), SourceError> {
        let source = test_source("younganimal");
        let filters = source.filters().await?;
        let [Filter::Select { values, .. }] = filters.as_slice() else {
            panic!("expected single select filter");
        };
        assert_eq!(values.len(), 14);
        assert_eq!(values.last().map(String::as_str), Some("グラビア"));
        Ok(())
    }

    #[tokio::test]
    async fn preferences_toggle_state() -> Result<(), SourceError> {
        let source = test_source("mangalt");
        let prefs = source.set_preference(0, PrefValue::Bool(false)).await?;
        assert!(matches!(
            prefs.first().expect("expected test fixture entry"),
            Preference::SwitchPreference {
                current_value: Some(false),
                ..
            }
        ));
        assert!(matches!(
            prefs.get(1).expect("expected test fixture entry"),
            Preference::SwitchPreference {
                current_value: Some(true),
                ..
            }
        ));
        Ok(())
    }
}
