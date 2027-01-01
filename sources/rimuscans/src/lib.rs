#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod parse;

use std::cmp::Reverse;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::webview::{TurnstileOptions, turnstile_token};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    GenresDto, HomeDto, LectureRequestDto, LectureResponseDto, ReaderDto, SeriesListDto,
    to_absolute_url,
};
use crate::filters::{filter_list, query_params};
use crate::parse::{
    decrypt_batch, decrypt_image_bytes, parse_chapters, parse_manga_details, parse_reader,
    parse_related,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub const NAME: &str = "Devil Scan";
const BASE_URL: &str = "https://devilscan.com";
const SOURCE_ID: i64 = 203_984_087_587_807_085;
const SHOW_PREMIUM_DEFAULT: bool = false;
const TURNSTILE_ACTION: &str = "lecture";

pub struct Rimuscans {
    info: SourceInfo,
    net: Net,
    webview: Option<Arc<dyn WebView>>,
    show_premium: Mutex<bool>,
    genres: Mutex<Option<Vec<String>>>,
}

impl Rimuscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self::build(lang, net, None)
    }

    #[must_use]
    pub fn with_webview(lang: &str, net: Net, webview: Arc<dyn WebView>, _now: Clock) -> Self {
        Self::build(lang, net, Some(webview))
    }

    fn build(lang: &str, net: Net, webview: Option<Arc<dyn WebView>>) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            webview,
            show_premium: Mutex::new(SHOW_PREMIUM_DEFAULT),
            genres: Mutex::new(None),
        }
    }

    fn is_premium_shown(&self) -> bool {
        self.show_premium.lock().is_ok_and(|guard| *guard)
    }

    fn genres_snapshot(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        String::from_utf8(response.body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn series_parse(&self, url: String) -> Result<MangasPage, SourceError> {
        let dto: SeriesListDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: dto
                .series
                .into_iter()
                .map(|entry| entry.into_smanga(BASE_URL))
                .collect(),
            has_next_page: dto.has_more,
        })
    }

    fn extract_slug(url: &Url) -> Option<String> {
        if url.host_str() != Some("devilscan.com") {
            return None;
        }
        let segments: Vec<&str> = url.path_segments()?.collect();
        let pos = segments
            .iter()
            .position(|segment| *segment == "manga" || *segment == "read")?;
        segments
            .get(pos + 1)
            .copied()
            .filter(|slug| !slug.is_empty())
            .map(str::to_owned)
    }

    async fn fetch_batch(&self, billet: &str, token: Option<&str>) -> Result<String, SourceError> {
        let body = serde_json::to_vec(&LectureRequestDto {
            b: billet,
            w: false,
            n: true,
            c: token,
        })
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .net
            .send(
                Request::post(format!("{BASE_URL}/api/lecture"), body)
                    .header("content-type", "application/json"),
            )
            .await?
            .success()?;
        let parsed: LectureResponseDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.l)
    }

    async fn collect_pages(
        &self,
        reader: ReaderDto,
        mut token: Option<String>,
    ) -> Result<Vec<(String, Option<String>)>, SourceError> {
        let mut pages = Vec::new();
        let mut billet = Some(reader.depart.billet);
        let mut cipher = reader.depart.lot;

        while pages.len() < reader.total {
            let Some(current_billet) = billet.take().filter(|value| !value.is_empty()) else {
                break;
            };
            let batch = if let Some(lot) = cipher.take() {
                lot
            } else {
                let current_token = token.take();
                self.fetch_batch(&current_billet, current_token.as_deref())
                    .await?
            };
            let (new_pages, next) = decrypt_batch(&batch, &current_billet)?;
            pages.extend(new_pages);
            billet = next;
        }
        Ok(pages)
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let body = self.get_text(format!("{BASE_URL}{}", manga.url)).await?;
        parse_related(&body, BASE_URL)
    }
}

#[async_trait]
impl Source for Rimuscans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.genres_snapshot() {
            return Ok(filter_list(Some(&genres)));
        }
        match self
            .get_json::<GenresDto>(format!("{BASE_URL}/api/admin/genres"))
            .await
        {
            Ok(dto) => {
                if let Ok(mut guard) = self.genres.lock() {
                    *guard = Some(dto.genres.clone());
                }
                Ok(filter_list(Some(&dto.genres)))
            }
            Err(_) => Ok(filter_list(None)),
        }
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::CheckBoxPreference {
            key: Some("show_premium_chapters".to_owned()),
            title: Some("Afficher les chapitres premium".to_owned()),
            summary: Some("Afficher les chapitres payants dans la liste.".to_owned()),
            enabled: true,
            visible: true,
            current_value: Some(self.is_premium_shown()),
            default: SHOW_PREMIUM_DEFAULT,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_premium.lock()
        {
            *guard = enabled;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_parse(format!("{BASE_URL}/api/series?sort=popular&page={page}"))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut entries = self
            .get_json::<HomeDto>(format!("{BASE_URL}/api/accueil"))
            .await?
            .sorties;
        entries.sort_by_key(|entry| Reverse(entry.last_release()));
        Ok(MangasPage {
            mangas: entries
                .into_iter()
                .map(|entry| entry.into_smanga(BASE_URL))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if let Ok(url) = Url::parse(trimmed)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = match Self::extract_slug(&url) {
                Some(slug) => {
                    let body = self.get_text(format!("{BASE_URL}/manga/{slug}")).await?;
                    vec![parse_manga_details(&body, BASE_URL)?]
                }
                None => Vec::new(),
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut url = Url::parse(&format!("{BASE_URL}/api/series"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            if trimmed.is_empty() {
                let genres = self.genres_snapshot();
                for (key, value) in query_params(filters, genres.as_deref()) {
                    pairs.append_pair(&key, &value);
                }
            } else {
                pairs.append_pair("search", query);
            }
            pairs.append_pair("page", &page.to_string());
        }
        self.series_parse(url.to_string()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let body = self.get_text(format!("{BASE_URL}{}", manga.url)).await?;
        let details = parse_manga_details(&body, BASE_URL)?;
        let slug = details
            .url
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let chapters = parse_chapters(&body, &slug, NAME, BASE_URL, self.is_premium_shown());
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self.get_text(format!("{BASE_URL}{}", chapter.url)).await?;
        let Some(reader) = parse_reader(&body) else {
            return Ok(Vec::new());
        };
        let token = match (&reader.humain, &self.webview) {
            (Some(humain), Some(webview)) => Some(
                turnstile_token(
                    webview.as_ref(),
                    BASE_URL,
                    &humain.cle,
                    TurnstileOptions {
                        action: Some(TURNSTILE_ACTION.to_owned()),
                        c_data: humain.sujet.clone(),
                        ..TurnstileOptions::default()
                    },
                )
                .await?,
            ),
            _ => None,
        };
        let pages = self.collect_pages(reader, token).await?;
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, (url, key))| {
                let mut image_url = to_absolute_url(&url, BASE_URL);
                if let Some(key) = key {
                    image_url.push('#');
                    image_url.push_str(&key);
                }
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw_url = self.image_url(page).await?;
        let (request_url, key_fragment) = match raw_url.split_once('#') {
            Some((url, fragment)) if !fragment.is_empty() => (url, Some(fragment)),
            _ => (raw_url.as_str(), None),
        };
        let mut fetched = self
            .net
            .send(Request::get(request_url))
            .await?
            .success()?
            .into_fetched();
        if let Some(key) = key_fragment {
            decrypt_image_bytes(key, &mut fetched.body)?;
        }
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|parsed| Self::extract_slug(&parsed).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let slug = Self::extract_slug(&parsed).ok_or(SourceError::NotFound)?;
        let body = self.get_text(format!("{BASE_URL}/manga/{slug}")).await?;
        let manga = parse_manga_details(&body, BASE_URL)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
