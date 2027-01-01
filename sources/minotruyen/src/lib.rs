#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod image;
mod nextjs;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use dto::{
    BookDetailResponse, BooksResponse, ChaptersResponse, ReaderChapter, ReaderPage, TagOption,
    TagsResponse,
};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://minotruyenv5.xyz";
const API_URL: &str = "https://api.cloudkk-v1.xyz/api";
const SOURCE_ID: i64 = 1_911_829_101_129_863_006;
const CATEGORY: &str = "manga";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const DRM_XOR_KEY: &str = "3141592653589793";
const DRM_PREFIX: &str = "#mino-v1|";
const DRM_FRAGMENT: &str = "mino:";

static CHUNK_SCRIPT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<script[^>]+src="([^"]*chunks[^"]*)""#).ok());
static API_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"NEXT_PUBLIC_API_URL\W+"(https?://[^"]+)""#).ok());

pub struct MinoTruyen {
    info: SourceInfo,
    net: Net,
    base: Mutex<String>,
    api_url: Mutex<Option<String>>,
    tags: Mutex<Option<Vec<TagOption>>>,
}

impl MinoTruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MinoTruyen Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("MinoTruyen Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            base: Mutex::new(BASE_URL.to_owned()),
            api_url: Mutex::new(None),
            tags: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.base
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn cached_api_url(&self) -> Option<String> {
        self.api_url.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_api_url(&self, url: String) {
        if let Ok(mut guard) = self.api_url.lock() {
            *guard = Some(url);
        }
    }

    fn cached_tags(&self) -> Option<Vec<TagOption>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_tags(&self, tags: Vec<TagOption>) {
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(tags);
        }
    }

    async fn api_url(&self) -> String {
        if let Some(url) = self.cached_api_url() {
            return url;
        }
        let probe = format!("{API_URL}/books?take=1&category={CATEGORY}");
        let resolved = match self.net.send(Request::get(probe)).await {
            Ok(response) if (200..300).contains(&response.code) => API_URL.to_owned(),
            _ => self
                .discovered_api_url()
                .await
                .unwrap_or_else(|| API_URL.to_owned()),
        };
        self.store_api_url(resolved.clone());
        resolved
    }

    async fn discovered_api_url(&self) -> Option<String> {
        let response = self
            .net
            .send(Request::get(self.base_url()))
            .await
            .ok()?
            .success()
            .ok()?;
        let html = response.text();
        let base = Url::parse(&response.url).ok()?;
        let selector = CHUNK_SCRIPT_RE.as_ref()?;
        for capture in selector.captures_iter(&html) {
            let source = capture.get(1)?.as_str();
            let url = base.join(source).ok()?;
            let script = self
                .net
                .send(Request::get(url.as_str()))
                .await
                .ok()?
                .success()
                .ok()?;
            let text = script.text();
            if let Some(api) = API_URL_RE.as_ref().and_then(|regex| {
                regex
                    .captures(&text)
                    .and_then(|capture| capture.get(1))
                    .map(|capture| format!("{}/api", capture.as_str()))
            }) {
                return Some(api);
            }
        }
        None
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn load_tags(&self) -> Result<Vec<TagOption>, SourceError> {
        if let Some(tags) = self.cached_tags() {
            return Ok(tags);
        }
        let api = self.api_url().await;
        let result: TagsResponse = self
            .get_json(&format!("{api}/books/tags?take=50&category={CATEGORY}"))
            .await?;
        self.store_tags(result.data.tags.clone());
        Ok(result.data.tags)
    }

    async fn manga_page(&self, url: &str, page: i32) -> Result<MangasPage, SourceError> {
        let result: BooksResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: result.to_mangas(&self.base_url()),
            has_next_page: result.has_next_page(page),
        })
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL.to_owned()),
            title: Some("Tên miền tự chọn".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some("Tên miền tự chọn".to_owned()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
            text: None,
        }]
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn build_url(base: &str, params: &[(&str, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(key);
        url.push('=');
        url.push_str(&query_encode(value));
    }
    url
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

fn filter_list(tags: &[TagOption]) -> Vec<Filter> {
    if tags.is_empty() {
        return Vec::new();
    }
    vec![Filter::Group {
        name: "Thể loại".to_owned(),
        filters: tags
            .iter()
            .map(|tag| Filter::CheckBox {
                name: tag.name.clone(),
                default: false,
            })
            .collect(),
    }]
}

fn selected_tag_ids(filters: &[FilterChange], tags: &[TagOption]) -> Vec<String> {
    let mut selected = vec![false; tags.len()];
    for change in filters.iter().filter(|change| change.position == 0) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state == Some(true)
            && let Ok(position) = usize::try_from(inner.position)
            && let Some(slot) = selected.get_mut(position)
        {
            *slot = true;
        }
    }
    tags.iter()
        .zip(selected)
        .filter(|(_, checked)| *checked)
        .map(|(tag, _)| tag.tag_id.to_string())
        .collect()
}

fn normalize_image_url(url: &str, base: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else if url.starts_with('/') {
        format!("{base}{url}")
    } else {
        url.to_owned()
    }
}

fn select_server<'a>(servers: &'a [ReaderPage], base: &str) -> Option<&'a ReaderPage> {
    servers
        .iter()
        .find(|page| {
            let host = Url::parse(&normalize_image_url(&page.image_url, base))
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_default();
            !host.is_empty() && !host.to_lowercase().contains("ibyteimg.com")
        })
        .or_else(|| servers.first())
}

fn decode_drm_map(drm_data: &str) -> Vec<(i32, i32)> {
    let cleaned: String = drm_data
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let Ok(encrypted) = base64::engine::general_purpose::STANDARD.decode(cleaned) else {
        return Vec::new();
    };
    let key = DRM_XOR_KEY.as_bytes();
    let plain: Vec<u8> = encrypted
        .iter()
        .zip(key.iter().cycle())
        .map(|(byte, mask)| byte ^ mask)
        .collect();
    let text = String::from_utf8_lossy(&plain);
    let Some(map) = text.strip_prefix(DRM_PREFIX) else {
        return Vec::new();
    };
    map.split('|')
        .filter_map(|token| {
            let (dest_y, height) = token.split_once('-')?;
            let dest_y = dest_y.parse::<i32>().ok()?;
            let height = height.parse::<i32>().ok()?;
            (dest_y >= 0 && height > 0).then_some((dest_y, height))
        })
        .collect()
}

fn with_drm_fragment(url: &str, strips: &[(i32, i32)]) -> String {
    if strips.is_empty() {
        return url.to_owned();
    }
    let map = strips
        .iter()
        .map(|(dest_y, height)| format!("{dest_y}-{height}"))
        .collect::<Vec<_>>()
        .join(",");
    match Url::parse(url) {
        Ok(mut parsed) => {
            parsed.set_fragment(Some(&format!("{DRM_FRAGMENT}{map}")));
            parsed.into()
        }
        Err(_) => url.to_owned(),
    }
}

fn page_urls(chapter: &ReaderChapter, base: &str) -> Vec<String> {
    let mut images = chapter.images.iter().collect::<Vec<_>>();
    images.sort_by_key(|image| image.order);
    images
        .into_iter()
        .filter_map(|image| select_server(&image.servers, base))
        .map(|page| {
            let normalized = normalize_image_url(&page.image_url, base);
            let strips = page
                .drm_data
                .as_deref()
                .map_or_else(Vec::new, decode_drm_map);
            with_drm_fragment(&normalized, &strips)
        })
        .collect()
}

#[async_trait]
impl Source for MinoTruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let Some(tags) = self.cached_tags() else {
            let _preload = self.load_tags().await;
            return Ok(vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }]);
        };
        Ok(filter_list(&tags))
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
            let trimmed = text.trim();
            let resolved = if trimmed.is_empty() {
                Some(BASE_URL.to_owned())
            } else {
                sanitize_base_url(trimmed)
            };
            if let Some(resolved) = resolved
                && let Ok(mut guard) = self.base.lock()
            {
                *guard = resolved;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let api = self.api_url().await;
        let url = build_url(
            &format!("{api}/books"),
            &[
                ("take", "24".to_owned()),
                ("page", page.to_string()),
                ("category", CATEGORY.to_owned()),
            ],
        );
        self.manga_page(&url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let tags = if filters.iter().any(|change| change.position == 0) {
            self.load_tags().await.unwrap_or_default()
        } else {
            Vec::new()
        };
        let include = selected_tag_ids(filters, &tags);
        let api = self.api_url().await;
        let mut params = vec![
            ("take", "24".to_owned()),
            ("page", page.to_string()),
            ("category", CATEGORY.to_owned()),
        ];
        if !query.is_empty() {
            params.push(("q", query.to_owned()));
        }
        for tag in include {
            params.push(("includeTags", tag));
        }
        self.manga_page(&build_url(&format!("{api}/books"), &params), page)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let book_id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let api = self.api_url().await;
        let mut details = if fetch_details {
            let result: BookDetailResponse =
                self.get_json(&format!("{api}/books/{book_id}")).await?;
            result.to_smanga(&self.base_url())
        } else {
            manga
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            let result: ChaptersResponse = self
                .get_json(&format!("{api}/books/{book_id}/chapters?order=desc"))
                .await?;
            result.to_chapters(&book_id)
        } else {
            chapters
        };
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
        let base = self.base_url();
        Ok((
            manga.map(|manga| format!("{base}/{CATEGORY}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}/{CATEGORY}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.base_url();
        let url = format!("{base}/{CATEGORY}{}", chapter.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let Some(reader) = nextjs::extract_reader(&response.text()) else {
            return Ok(Vec::new());
        };
        let chapter_id = chapter
            .url
            .rsplit('/')
            .next()
            .and_then(|id| id.parse::<i32>().ok());
        if chapter_id.is_some_and(|id| id != reader.chapter_id) {
            return Ok(Vec::new());
        }
        Ok(page_urls(&reader, &base)
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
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
        let parsed = Url::parse(&raw_url).ok();
        let fragment = parsed.as_ref().and_then(Url::fragment).map(str::to_owned);
        let request_url = match parsed {
            Some(mut url) if fragment.is_some() => {
                url.set_fragment(None);
                url.into()
            }
            _ => raw_url,
        };
        let fetched = self.fetch_file(&request_url).await?;
        let descramble = fragment
            .as_deref()
            .filter(|fragment| fragment.starts_with(DRM_FRAGMENT))
            .is_some_and(|fragment| !image::strips(fragment).is_empty());
        let fetched = if descramble {
            Fetched {
                content_type: "image/jpeg".to_owned(),
                body: image::descramble(&fetched.body, fragment.as_deref().unwrap_or_default())?,
            }
        } else {
            fetched
        };
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }
}

fn sanitize_base_url(text: &str) -> Option<String> {
    let parsed = Url::parse(text).ok()?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = parsed
        .port()
        .filter(|&port| port != default_port)
        .map_or_else(String::new, |port| format!(":{port}"));
    Some(format!("{scheme}://{host}{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: i32) -> TagOption {
        TagOption {
            name: format!("tag{id}"),
            tag_id: id,
        }
    }

    #[test]
    fn base_urls_are_sanitized_like_the_preference() {
        assert_eq!(
            sanitize_base_url("https://Example.com:443/abc?x=1").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            sanitize_base_url("http://example.com:8080").as_deref(),
            Some("http://example.com:8080")
        );
        assert_eq!(sanitize_base_url("not a url"), None);
    }

    #[test]
    fn drm_maps_are_xored_and_parsed() {
        let plain = "#mino-v1|0-100|100-50";
        let key = DRM_XOR_KEY.as_bytes();
        let encrypted: Vec<u8> = plain
            .bytes()
            .enumerate()
            .map(|(index, byte)| byte ^ *key.get(index % key.len()).unwrap())
            .collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(encrypted);
        assert_eq!(decode_drm_map(&encoded), vec![(0, 100), (100, 50)]);
        assert_eq!(decode_drm_map("not base64!"), Vec::new());
    }

    #[test]
    fn selected_tags_follow_the_filter_order() {
        let tags = vec![tag(1), tag(2), tag(3)];
        let change = |position: i32| FilterChange {
            position: 0,
            group_change: Some(Box::new(FilterChange {
                position,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            selected_tag_ids(&[change(2), change(0)], &tags),
            vec!["1", "3"]
        );
    }

    #[test]
    fn page_urls_choose_a_non_ibyte_server() {
        let chapter = ReaderChapter {
            chapter_id: 1,
            images: vec![dto::ReaderImage {
                order: 0,
                servers: vec![
                    ReaderPage {
                        image_url: "https://p21-ad-sg.ibyteimg.com/obj/x".to_owned(),
                        drm_data: None,
                    },
                    ReaderPage {
                        image_url: "//cdn.example/1.jpg".to_owned(),
                        drm_data: None,
                    },
                ],
            }],
        };
        assert_eq!(
            page_urls(&chapter, "https://minotruyenv5.xyz"),
            vec!["https://cdn.example/1.jpg"]
        );
    }
}
