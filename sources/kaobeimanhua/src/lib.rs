#[cfg(target_arch = "wasm32")]
mod wasm;

mod crypto;
mod date;
mod dto;
mod filters;
mod markdown;
mod query;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use std::sync::LazyLock;
use tokio::sync::mpsc::Sender;

use crate::crypto::{aes_cbc_decrypt, decode_hex};
use crate::dto::{
    ChapterDto, ChapterListDto, ComicDetailsDto, ComicListDto, GroupDto, ImageDto, ResponseDto,
    parse_json,
};
use crate::filters::{filter_list, ordering, theme};
use crate::query::query_encode;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "拷貝漫畫";
const BASE_URL: &str = "https://www.mangacopy.com";
const SOURCE_ID: i64 = 4_455_255_049_118_963_922;
const MIRRORS: &[&str] = &[
    "https://www.mangacopy.com",
    "https://www.copy4000.com",
    "https://www.copy5000.com",
    "https://www.copy20.com",
    "https://www.copymanga.fun",
];
const MIRROR_LABELS: &[&str] = &[
    "www.mangacopy.com",
    "www.copy4000.com",
    "www.copy5000.com",
    "www.copy20.com",
    "www.copymanga.fun",
];
const API_URL: &str = "https://api.copy4000.com/api/v3";
const WEB_VERSION: &str = "2026.10.16";
const PAGE_SIZE: i32 = 30;
const CHAPTER_PAGE_SIZE: i32 = 500;
const MOBILE_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/141.0.0.0 Mobile Safari/537.36";

static KEY_REGEX: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"var cct = '([^']*)'").ok());
static CONTENT_KEY_REGEX: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"var contentKey = '([^']*)'").ok());
static ANDROID_PLATFORM_REGEX: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"\(Linux; Android[^)]*\)").ok());

pub struct Kaobeimanhua {
    info: SourceInfo,
    net: Net,
    mirror: std::sync::Mutex<usize>,
}

impl Kaobeimanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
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
            mirror: std::sync::Mutex::new(0),
        }
    }

    fn base_url(&self) -> &'static str {
        let index = self
            .mirror
            .lock()
            .map_or(0, |guard| (*guard).min(MIRRORS.len().saturating_sub(1)));
        MIRRORS.get(index).copied().unwrap_or(BASE_URL)
    }

    fn api_headers() -> Vec<(&'static str, &'static str)> {
        vec![
            ("platform", "1"),
            ("version", WEB_VERSION),
            ("User-Agent", MOBILE_USER_AGENT),
        ]
    }

    fn desktop_headers() -> Vec<(&'static str, String)> {
        vec![("User-Agent", desktop_user_agent())]
    }

    fn api_url(path: &str, params: &[(&str, Option<&str>)]) -> String {
        let mut url = format!("{API_URL}/{path}");
        let mut first = true;
        for (name, value) in params {
            let Some(value) = value else {
                continue;
            };
            url.push(if first { '?' } else { '&' });
            first = false;
            url.push_str(name);
            url.push('=');
            url.push_str(&query_encode(value));
        }
        url
    }

    async fn api<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, Option<&str>)],
    ) -> Result<T, SourceError> {
        let mut request = Request::get(Self::api_url(path, params));
        for (name, value) in Self::api_headers() {
            request = request.header(name, value);
        }
        let response = self.net.send(request).await?.success()?;
        let envelope: ResponseDto<T> = parse_json(&response.text())?;
        if envelope.code != 200 {
            return Err(SourceError::Other(envelope.message));
        }
        Ok(envelope.results)
    }

    async fn get_comics(
        &self,
        page: i32,
        ordering: &str,
        theme: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let limit = PAGE_SIZE.to_string();
        let offset = (page - 1).saturating_mul(PAGE_SIZE).to_string();
        let list: ComicListDto = self
            .api(
                "comics",
                &[
                    ("ordering", Some(ordering)),
                    ("theme", theme),
                    ("limit", Some(&limit)),
                    ("offset", Some(&offset)),
                ],
            )
            .await?;
        Ok(list.into_mangas_page())
    }

    async fn get_comic(&self, path_word: &str) -> Result<ComicDetailsDto, SourceError> {
        self.api(&format!("comic2/{path_word}"), &[("platform", Some("1"))])
            .await
    }

    async fn get_chapters(
        &self,
        path_word: &str,
        group: &GroupDto,
    ) -> Result<Vec<SChapter>, SourceError> {
        let limit = CHAPTER_PAGE_SIZE.to_string();
        let mut collected: Vec<ChapterDto> = Vec::new();
        loop {
            let offset = collected.len().to_string();
            let page: ChapterListDto = self
                .api(
                    &format!("comic/{path_word}/group/{}/chapters", group.path_word),
                    &[("limit", Some(&limit)), ("offset", Some(&offset))],
                )
                .await?;
            let empty = page.list.is_empty();
            collected.extend(page.list);
            let count = i64::try_from(collected.len()).unwrap_or(i64::MAX);
            if count >= page.total || empty {
                break;
            }
        }
        Ok(collected
            .iter()
            .rev()
            .map(|chapter| chapter.to_schapter(group))
            .collect())
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        let mut parts = chapter.url.split('/');
        let path_word = parts.next().unwrap_or_default();
        let uuid = parts.next().unwrap_or_default();
        format!("{}/comic/{path_word}/chapter/{uuid}", self.base_url())
    }

    async fn get_chapter_html(&self, url: String) -> Result<String, SourceError> {
        let mut request = Request::get(url);
        for (name, value) in Self::desktop_headers() {
            request = request.header(name, &value);
        }
        Ok(self.net.send(request).await?.success()?.text())
    }
}

fn desktop_user_agent() -> String {
    let replaced = ANDROID_PLATFORM_REGEX.as_ref().map_or_else(
        || MOBILE_USER_AGENT.to_owned(),
        |re| {
            re.replace(MOBILE_USER_AGENT, "(Windows NT 10.0; Win64; x64)")
                .into_owned()
        },
    );
    replaced.replace(" Mobile Safari/", " Safari/")
}

fn first_match(regex: Option<&regex::Regex>, text: &str) -> Option<String> {
    regex?
        .captures(text)?
        .get(1)
        .map(|group| group.as_str().to_owned())
}

#[async_trait]
impl Source for Kaobeimanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self
            .mirror
            .lock()
            .map_or(0, |guard| (*guard).min(MIRRORS.len().saturating_sub(1)));
        Ok(vec![Preference::ListPreference {
            key: Some("preferred_mirror".to_owned()),
            title: Some("镜像站点".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current.to_string()),
            default: Some("0".to_owned()),
            entries: MIRROR_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(val) = value
        {
            let index = val.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
            if let Ok(mut guard) = self.mirror.lock() {
                *guard = index;
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comics(page, "-popular", None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comics(page, "-datetime_updated", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let ordering = ordering(filters);
            let theme = theme(filters);
            return self.get_comics(page, &ordering, theme.as_deref()).await;
        }
        let limit = PAGE_SIZE.to_string();
        let offset = (page - 1).saturating_mul(PAGE_SIZE).to_string();
        let trimmed = query.trim();
        let list: ComicListDto = self
            .api(
                "search/comic",
                &[
                    ("platform", Some("1")),
                    ("q", Some(trimmed)),
                    ("q_type", Some("")),
                    ("limit", Some(&limit)),
                    ("offset", Some(&offset)),
                ],
            )
            .await?;
        Ok(list.into_mangas_page())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = self.get_comic(&manga.url).await?;
        let chapter_list = if fetch_chapters {
            let mut all = Vec::new();
            for (_, group) in &comic.groups.0 {
                all.extend(self.get_chapters(&manga.url, group).await?);
            }
            all
        } else {
            chapters
        };
        let mut details = comic.comic.to_smanga_details();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{}/comic/{}", self.base_url(), manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let html = self.get_chapter_html(self.chapter_url(chapter)).await?;
        let doc = Html::parse_document(&html);
        let selector = scraper::Selector::parse("script")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let script = doc
            .select(&selector)
            .map(|element| element.text().collect::<String>())
            .find(|text| text.to_lowercase().contains("contentkey"))
            .ok_or_else(|| SourceError::Other("contentKey script not found".to_owned()))?;
        let key = first_match(KEY_REGEX.as_ref(), &script)
            .ok_or_else(|| SourceError::Other("cct key not found".to_owned()))?;
        let content_key = first_match(CONTENT_KEY_REGEX.as_ref(), &script)
            .ok_or_else(|| SourceError::Other("contentKey not found".to_owned()))?;
        if content_key.is_empty() {
            return Ok(Vec::new());
        }
        let iv: String = content_key.chars().take(16).collect();
        let payload: String = content_key.chars().skip(16).collect();
        let plain = aes_cbc_decrypt(key.as_bytes(), iv.as_bytes(), &decode_hex(&payload)?)?;
        let text = String::from_utf8_lossy(&plain);
        let images: Vec<ImageDto> = parse_json(&text)?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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
