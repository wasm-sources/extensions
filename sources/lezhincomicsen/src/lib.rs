mod dto;
mod unshuffler;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response, nextjs};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ComicPageDto, ContentDto, ErrorDto, GenreDto, ListDto, PermissionDto, SignedUrlDto,
    ViewerStateDto,
};
use crate::unshuffler::unshuffle_webp;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 2_387_624_497_296_551_118;
const BASE_URL: &str = "https://www.lezhinus.com";
const LOCALE: &str = "en-US";
const PAGE_SIZE: i32 = 30;
const SEARCH_SIZE: i32 = 100;
const LOGIN_REQUIRED: i32 = -62_640;
const PAYMENT_REQUIRED: i32 = -62_402;
const IMAGE_HOST: &str = "rcdn.lezhin.com";
const IMAGE_URL: &str = "https://rcdn.lezhin.com/v2";
const QUALITY: &str = "40";
const PREF_SHOW_LOCKED: &str = "show_locked";
const PREF_SHOW_ADULT: &str = "show_adult";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

type SearchOffsetMap = HashMap<(String, bool, i32), i32>;

static SEARCH_OFFSETS: LazyLock<Mutex<SearchOffsetMap>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct SiteList {
    name: &'static str,
    path: &'static str,
    params: &'static [(&'static str, &'static str)],
}

const POPULAR: SiteList = SiteList {
    name: "Real-Time Ranking",
    path: "ranking",
    params: &[("rankType", "realtime"), ("filter", "all")],
};

const LATEST: SiteList = SiteList {
    name: "Originals",
    path: "weekday",
    params: &[("filter", "original")],
};

const LISTS: &[SiteList] = &[
    POPULAR,
    SiteList {
        name: "New Releases Ranking",
        path: "ranking",
        params: &[("rankType", "realtime"), ("filter", "new")],
    },
    SiteList {
        name: "Event Ranking",
        path: "ranking",
        params: &[("rankType", "realtime"), ("filter", "event")],
    },
    LATEST,
    SiteList {
        name: "New",
        path: "weekday",
        params: &[("filter", "new")],
    },
    SiteList {
        name: "Monday",
        path: "weekday",
        params: &[("filter", "mon")],
    },
    SiteList {
        name: "Tuesday",
        path: "weekday",
        params: &[("filter", "tue")],
    },
    SiteList {
        name: "Wednesday",
        path: "weekday",
        params: &[("filter", "wed")],
    },
    SiteList {
        name: "Thursday",
        path: "weekday",
        params: &[("filter", "thu")],
    },
    SiteList {
        name: "Friday",
        path: "weekday",
        params: &[("filter", "fri")],
    },
    SiteList {
        name: "Saturday",
        path: "weekday",
        params: &[("filter", "sat")],
    },
    SiteList {
        name: "Sunday",
        path: "weekday",
        params: &[("filter", "sun")],
    },
    SiteList {
        name: "Every ten days",
        path: "weekday",
        params: &[("filter", "day_10")],
    },
    SiteList {
        name: "Completed",
        path: "weekday",
        params: &[("filter", "completed")],
    },
    SiteList {
        name: "Free",
        path: "free",
        params: &[],
    },
    SiteList {
        name: "Genre +: Popular",
        path: "menu",
        params: &[("menu", "genreplus"), ("order", "popular")],
    },
    SiteList {
        name: "Genre +: New",
        path: "menu",
        params: &[("menu", "genreplus"), ("order", "new")],
    },
];

struct Viewer {
    state: ViewerStateDto,
    permission: PermissionDto,
    signature: SignedUrlDto,
}

enum ViewerPage {
    Loaded(Viewer),
    Error(Option<ErrorDto>),
}

pub struct LezhinComicsEn {
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_locked: Mutex<bool>,
    show_adult: Mutex<bool>,
    genres: Mutex<Option<Vec<GenreDto>>>,
    last_signature: tokio::sync::Mutex<Option<(String, SignedUrlDto)>>,
}

impl LezhinComicsEn {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Lezhin Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Lezhin Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            show_locked: Mutex::new(false),
            show_adult: Mutex::new(false),
            genres: Mutex::new(None),
            last_signature: tokio::sync::Mutex::new(None),
        }
    }

    fn shows_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|value| *value)
    }

    fn shows_adult(&self) -> bool {
        self.show_adult.lock().is_ok_and(|value| *value)
    }

    fn api_request(&self, url: &Url, referer: Option<&str>) -> Request {
        let mut request = Request::get(url.as_str()).header("X-LZ-Locale", LOCALE);
        if let Some(referer_path) = referer {
            request = request.header("Referer", format!("{BASE_URL}{referer_path}"));
        }
        if self.shows_adult() {
            request = request
                .header("x-lz-adult", "2")
                .header("x-lz-allowadult", "true");
        }
        request
    }

    fn build_manga_url(&self, alias: &str) -> String {
        if let Ok(mut url) = Url::parse(BASE_URL) {
            if let Ok(mut segments) = url.path_segments_mut() {
                segments.push(&self.info.lang);
                segments.push("comic");
                segments.push(alias);
            }
            return url.into();
        }
        format!("{BASE_URL}/{}/comic/{alias}", self.info.lang)
    }

    fn build_chapter_url(&self, chapter_url: &str) -> String {
        if let Ok(mut url) = Url::parse(BASE_URL) {
            if let Ok(mut segments) = url.path_segments_mut() {
                segments.push(&self.info.lang);
                segments.push("comic");
                for segment in chapter_url.split('/') {
                    segments.push(segment);
                }
            }
            return url.into();
        }
        format!("{BASE_URL}/{}/comic/{chapter_url}", self.info.lang)
    }

    async fn browse(
        &self,
        list: &SiteList,
        page: i32,
        genre: &str,
        completed_only: bool,
    ) -> Result<MangasPage, SourceError> {
        let ranking = list.path == "ranking";
        let mut url = Url::parse(&format!("{BASE_URL}/lz-api/v2/content-list/{}", list.path))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for &(key, value) in list.params {
                pairs.append_pair(key, value);
            }
            if ranking || list.path == "menu" {
                pairs.append_pair("genres", genre);
            }
            if list.path == "menu" && completed_only {
                pairs.append_pair("state", "completed");
            }
            if ranking {
                pairs.append_pair("limit", "100");
            } else {
                let offset = page.saturating_sub(1).saturating_mul(PAGE_SIZE);
                pairs.append_pair("offset", &offset.to_string());
                pairs.append_pair("limit", &PAGE_SIZE.to_string());
            }
        }
        let response = self
            .net
            .send(self.api_request(&url, None))
            .await?
            .success()?;
        let result: ListDto<ContentDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = result.data.iter().map(ContentDto::to_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: !ranking && result.has_next,
        })
    }

    async fn search_query(
        &self,
        page: i32,
        query: &str,
        completed_only: bool,
    ) -> Result<MangasPage, SourceError> {
        let key = (query.to_owned(), completed_only, page);
        let mut offset = SEARCH_OFFSETS
            .lock()
            .ok()
            .and_then(|map| map.get(&key).copied())
            .unwrap_or_else(|| page.saturating_sub(1).saturating_mul(SEARCH_SIZE));
        let show_adult = self.shows_adult();
        let referer = format!("/{}/search", self.info.lang);
        let mut mangas = Vec::new();
        let mut has_next_page;
        loop {
            let mut url = Url::parse(&format!("{BASE_URL}/lz-api/v2/advanced-search"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("q", query);
                pairs.append_pair("t", "all");
                pairs.append_pair("order", "popular");
                if completed_only {
                    pairs.append_pair("state", "completed");
                }
                pairs.append_pair("offset", &offset.to_string());
                pairs.append_pair("limit", &SEARCH_SIZE.to_string());
            }
            let response = self
                .net
                .send(self.api_request(&url, Some(&referer)))
                .await?
                .success()?;
            let list: ListDto<ContentDto> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let count = i32::try_from(list.data.len()).unwrap_or(i32::MAX);
            offset = offset.saturating_add(count);
            for item in &list.data {
                if show_adult || !item.adult {
                    mangas.push(item.to_smanga());
                }
            }
            has_next_page = list.has_next && !list.data.is_empty();
            let current_len = i32::try_from(mangas.len()).unwrap_or(i32::MAX);
            if current_len >= PAGE_SIZE / 2 || !has_next_page {
                break;
            }
        }
        if let Ok(mut map) = SEARCH_OFFSETS.lock() {
            map.insert(
                (query.to_owned(), completed_only, page.saturating_add(1)),
                offset,
            );
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn comic_page(&self, alias: &str) -> Result<ComicPageDto, SourceError> {
        let response = self
            .net
            .send(Request::get(self.build_manga_url(alias)))
            .await?
            .success()?;
        let parsed_url =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let is_comic = parsed_url
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            == Some("comic");
        if !is_comic {
            return Err(SourceError::Other(
                "This is an adult series. Log in via WebView with adult content turned on"
                    .to_owned(),
            ));
        }
        let content_type = response_content_type(&response);
        let comic: Option<ComicPageDto> =
            nextjs::extract_optional(content_type, &response.body, |value| {
                value
                    .as_object()
                    .is_some_and(|obj| obj.contains_key("content") && obj.contains_key("episodes"))
            })?;
        comic.ok_or_else(|| SourceError::Other("Series not found. Check it in WebView".to_owned()))
    }

    async fn viewer(&self, chapter_url: &str) -> Result<Option<Viewer>, SourceError> {
        let response = self
            .net
            .send(Request::get(self.build_chapter_url(chapter_url)))
            .await?
            .success()?;
        match parse_viewer_page(&response)? {
            ViewerPage::Loaded(viewer) => Ok(Some(viewer)),
            ViewerPage::Error(Some(error)) if error.code == PAYMENT_REQUIRED => Ok(None),
            ViewerPage::Error(Some(error)) if error.code == LOGIN_REQUIRED => Err(
                SourceError::Other("Log in via WebView to read this episode".to_owned()),
            ),
            ViewerPage::Error(Some(error)) => {
                let message = error
                    .description
                    .split_once("] ")
                    .map_or(error.description.as_str(), |(_, rest)| rest);
                Err(SourceError::Other(message.to_owned()))
            }
            ViewerPage::Error(None) => Err(SourceError::Other(
                "Episode not found. Check it in WebView".to_owned(),
            )),
        }
    }

    async fn fresh_signature(
        &self,
        chapter_url: &str,
        expired_policy: Option<&str>,
    ) -> Result<SignedUrlDto, SourceError> {
        {
            let guard = self.last_signature.lock().await;
            if let Some((cached_chapter, cached_sig)) = guard.as_ref()
                && cached_chapter == chapter_url
                && Some(cached_sig.policy.as_str()) != expired_policy
            {
                return Ok(cached_sig.clone());
            }
        }
        let viewer = self
            .viewer(chapter_url)
            .await?
            .ok_or_else(|| SourceError::Other("This episode has to be bought".to_owned()))?;
        let signature = viewer.signature;
        *self.last_signature.lock().await = Some((chapter_url.to_owned(), signature.clone()));
        Ok(signature)
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/lz-api/v2/genre-list/all"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .net
            .send(self.api_request(&url, None))
            .await?
            .success()?;
        let list: ListDto<GenreDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(list.data.clone());
        }
        Ok(list.data)
    }

    fn build_filters(&self, genres: Option<&[GenreDto]>) -> Vec<Filter> {
        let mut filters = vec![Filter::Select {
            name: "List".to_owned(),
            values: LISTS.iter().map(|list| list.name.to_owned()).collect(),
            default: 0,
        }];
        if let Some(items) = genres {
            let show_adult = self.shows_adult();
            let mut values = vec!["All".to_owned()];
            for genre in items {
                if show_adult || !genre.is_adult {
                    values.push(genre.label.clone());
                }
            }
            filters.push(Filter::Select {
                name: "Genre (rankings, Genre +)".to_owned(),
                values,
                default: 0,
            });
        }
        filters.push(Filter::CheckBox {
            name: "Completed only (search, Genre +)".to_owned(),
            default: false,
        });
        if genres.is_none() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    fn visible_genres(&self) -> Option<Vec<GenreDto>> {
        let show_adult = self.shows_adult();
        self.genres.lock().ok().and_then(|guard| {
            guard.as_ref().map(|items| {
                items
                    .iter()
                    .filter(|genre| show_adult || !genre.is_adult)
                    .cloned()
                    .collect()
            })
        })
    }
}

#[async_trait]
impl Source for LezhinComicsEn {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(&POPULAR, page, "", false).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(&LATEST, page, "", false).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.visible_genres();
        let mut list_index = 0_usize;
        let mut genre_index = 0_usize;
        let mut completed_only = false;
        for change in filters {
            match change.position {
                0 => {
                    if let Some(state) = change.select_state {
                        list_index = usize::try_from(state).unwrap_or(0);
                    }
                }
                1 => {
                    if let Some(state) = change.select_state {
                        genre_index = usize::try_from(state).unwrap_or(0);
                    } else if let Some(checked) = change.check_box_state {
                        completed_only = checked;
                    }
                }
                2 => {
                    if let Some(checked) = change.check_box_state {
                        completed_only = checked;
                    }
                }
                _ => {}
            }
        }
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            return self.search_query(page, trimmed, completed_only).await;
        }
        let list = LISTS.get(list_index).unwrap_or(&POPULAR);
        let genre_id = genres
            .as_deref()
            .and_then(|items| genre_index.checked_sub(1).and_then(|idx| items.get(idx)))
            .map_or("", |genre| genre.id.as_str());
        self.browse(list, page, genre_id, completed_only).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(self.build_filters(Some(&genres)));
        }
        let filters = self.build_filters(None);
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
        let comic = self.comic_page(&manga.url).await?;
        let now = (self.now)();
        Ok(MangaUpdate {
            manga: comic.to_smanga(&manga.url),
            chapters: comic.to_schapters(&manga.url, false, self.shows_locked(), now),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.build_manga_url(&item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.build_chapter_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(viewer) = self.viewer(&chapter.url).await? else {
            return Ok(Vec::new());
        };
        let episode = &viewer.state.episode;
        let media = &viewer.state.media;
        let cuts = if media.scroll_view.is_empty() {
            &media.page_view
        } else {
            &media.scroll_view
        };
        let mut pages = Vec::new();
        for cut in cuts
            .iter()
            .filter(|cut| cut.cut_type.is_none() || cut.cut_type.as_deref() == Some("contents"))
        {
            let path = cut.path.trim_start_matches('/');
            let mut url = Url::parse(&format!("{IMAGE_URL}/{path}.webp"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("purchased", &viewer.permission.is_collected.to_string());
                pairs.append_pair("q", QUALITY);
                pairs.append_pair("updated", &episode.updated_at.to_string());
                pairs.append_pair("Policy", &viewer.signature.policy);
                pairs.append_pair("Signature", &viewer.signature.signature);
                pairs.append_pair("Key-Pair-Id", &viewer.signature.key_pair_id);
            }
            let fragment = if media.image_shuffle && !cut.is_gif {
                format!("{},{}", chapter.url, episode.id)
            } else {
                chapter.url.clone()
            };
            url.set_fragment(Some(&fragment));
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(url.into()),
                music_key: None,
            });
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
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw_url = self.image_url(page).await?;
        let mut parsed =
            Url::parse(&raw_url).map_err(|error| SourceError::Other(error.to_string()))?;
        if parsed.host_str() != Some(IMAGE_HOST) {
            let response = self.net.send(Request::get(&raw_url)).await?.success()?;
            let content_type = response_content_type(&response).to_owned();
            return Ok(Fetched {
                body: response.body,
                content_type,
            });
        }
        let fragment = parsed.fragment().map(str::to_owned);
        parsed.set_fragment(None);
        let (chapter_url, shuffle_seed) = parse_fragment(fragment.as_deref());
        let mut response = self.net.send(Request::get(parsed.as_str())).await?;
        if response.code == 403
            && let Some(chapter) = chapter_url
        {
            let expired_policy = parsed
                .query_pairs()
                .find(|(key, _)| key == "Policy")
                .map(|(_, value)| value.into_owned());
            let signature = self
                .fresh_signature(&chapter, expired_policy.as_deref())
                .await?;
            let signed = replace_signature(parsed, &signature);
            response = self.net.send(Request::get(signed.as_str())).await?;
        }
        let response = response.success()?;
        if let Some(seed) = shuffle_seed {
            let bytes = unshuffle_webp(&response.body, seed)?;
            return Ok(Fetched {
                body: bytes,
                content_type: "image/webp".to_owned(),
            });
        }
        let content_type = response_content_type(&response).to_owned();
        Ok(Fetched {
            body: response.body,
            content_type,
        })
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response_content_type(&response).to_owned();
        Ok(Fetched {
            body: response.body,
            content_type,
        })
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![
            Preference::SwitchPreference {
                key: Some(PREF_SHOW_LOCKED.to_owned()),
                title: Some("Show locked episodes".to_owned()),
                summary: Some(
                    "Also lists episodes to buy, episodes that turn free later and episodes no longer sold"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.shows_locked()),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(PREF_SHOW_ADULT.to_owned()),
                title: Some("Show adult series".to_owned()),
                summary: Some(
                    "They open after logging in via WebView with adult content turned on"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.shows_adult()),
                default: false,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Bool(enabled) = value {
            if position == 0
                && let Ok(mut guard) = self.show_locked.lock()
            {
                *guard = enabled;
            } else if position == 1
                && let Ok(mut guard) = self.show_adult.lock()
            {
                *guard = enabled;
            }
        }
        self.preferences().await
    }
}

fn response_content_type(response: &Response) -> &str {
    response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map_or("application/octet-stream", |(_, value)| value.as_str())
}

fn parse_viewer_page(response: &Response) -> Result<ViewerPage, SourceError> {
    let content_type = response_content_type(response);
    let state: Option<ViewerStateDto> =
        nextjs::extract_optional(content_type, &response.body, |value| {
            value
                .as_object()
                .is_some_and(|obj| obj.contains_key("episode") && obj.contains_key("media"))
        })?;
    let permission: Option<PermissionDto> =
        nextjs::extract_optional(content_type, &response.body, |value| {
            value.as_object().is_some_and(|obj| {
                obj.contains_key("isCollected") && obj.contains_key("firstCheckType")
            })
        })?;
    let signature: Option<SignedUrlDto> =
        nextjs::extract_optional(content_type, &response.body, |value| {
            value.as_object().is_some_and(|obj| {
                obj.contains_key("Policy")
                    && obj.contains_key("Signature")
                    && obj.contains_key("Key-Pair-Id")
            })
        })?;
    if let (Some(state), Some(permission), Some(signature)) = (state, permission, signature) {
        return Ok(ViewerPage::Loaded(Viewer {
            state,
            permission,
            signature,
        }));
    }
    let error: Option<ErrorDto> =
        nextjs::extract_optional(content_type, &response.body, |value| {
            value.as_object().is_some_and(|obj| {
                obj.get("code")
                    .and_then(Value::as_i64)
                    .is_some_and(|code| code < 0)
            })
        })?;
    Ok(ViewerPage::Error(error))
}

fn parse_fragment(fragment: Option<&str>) -> (Option<String>, Option<i64>) {
    let Some(text) = fragment else {
        return (None, None);
    };
    let mut parts = text.split(',');
    let chapter = parts
        .next()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let seed = parts.next().and_then(|value| value.parse::<i64>().ok());
    (chapter, seed)
}

fn replace_signature(mut url: Url, signature: &SignedUrlDto) -> Url {
    let preserved: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| !matches!(key.as_ref(), "Policy" | "Signature" | "Key-Pair-Id"))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    {
        let mut pairs = url.query_pairs_mut();
        pairs.clear();
        for (key, value) in preserved {
            pairs.append_pair(&key, &value);
        }
        pairs.append_pair("Policy", &signature.policy);
        pairs.append_pair("Signature", &signature.signature);
        pairs.append_pair("Key-Pair-Id", &signature.key_pair_id);
    }
    url
}
