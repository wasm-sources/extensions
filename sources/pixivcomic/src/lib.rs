#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod grid;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use dto::{
    ApiResponse, CategoryResponse, ChapterResponse, DetailsResponse, OfficialWork, PopularResponse,
    Product, ProductResponse, Ranking, SeriesResponse, StoreSearchResponse, Variant,
    ViewerResponse,
};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page as SPage, PrefValue, Preference,
    SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use image::DynamicImage;
use image::codecs::jpeg::JpegEncoder;
use regex::Regex;
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic.pixiv.net";
const API_URL: &str = "https://comic.pixiv.net/api/app";
const SOURCE_ID: i64 = 2_937_751_339_618_832_603;
const HIDE_LOCKED_PREF: &str = "hide_locked";
const FILTER_HINT: &str = "「リセット」をタップしてフィルターを読み込む";
const HEADER_SEARCH: &str = "キーワード検索時はフィルターが無視されます";
const HEADER_ONE: &str = "フィルターは一度に1つのみ使用できます";
const PAGE_SIZE: i32 = 30;
const GRID_KEY_HEADER: &str = "X-Cobalt-Thumber-Parameter-GridShuffle-Key";
const JPEG_QUALITY: u8 = 95;
const SCRIPT_ERROR: &str = "ビューアーの仕様が変更されました。拡張機能を更新してください。";
const READER_LOCKED: &str = "WebViewでログインし、この話を購入してください。";
static SHUFFLE_SALT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"gridsize,"([^"]+)",[\w$]+\.key"#).ok());

pub struct Pixivcomic {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
    categories: Mutex<Option<Vec<String>>>,
}

impl Pixivcomic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Pixivコミック".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Pixivコミック ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
            categories: Mutex::new(None),
        }
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn cached_categories(&self) -> Option<Vec<String>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_categories(&self, categories: Vec<String>) {
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories);
        }
    }

    fn api_request(url: String) -> Request {
        Request::get(url).header("X-Requested-With", "pixivcomic")
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Self::api_request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn get_json_any<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Self::api_request(url)).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn load_categories(&self) -> Result<Vec<String>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(categories);
        }
        let result: ApiResponse<CategoryResponse> =
            self.get_json(format!("{API_URL}/categories")).await?;
        let names = result
            .data
            .categories
            .into_iter()
            .map(|category| category.name)
            .collect::<Vec<_>>();
        self.store_categories(names.clone());
        Ok(names)
    }

    async fn series_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let result: ApiResponse<SeriesResponse> = self.get_json(url).await?;
        let series = result.data;
        Ok(MangasPage {
            mangas: series
                .official_works
                .iter()
                .map(dto::OfficialWork::to_smanga)
                .collect(),
            has_next_page: series.has_next_page(),
        })
    }

    async fn fetch_official_work(&self, manga_id: &str) -> Result<dto::OfficialWork, SourceError> {
        let result: ApiResponse<DetailsResponse> = self
            .get_json(format!("{API_URL}/works/v5/{manga_id}"))
            .await?;
        Ok(result.data.official_work)
    }

    async fn fetch_episodes(&self, manga_id: &str) -> Result<Vec<dto::Episode>, SourceError> {
        let result: ApiResponse<ChapterResponse> = self
            .get_json(format!("{API_URL}/works/{manga_id}/episodes/v2?order=desc"))
            .await?;
        Ok(result
            .data
            .episodes
            .into_iter()
            .filter_map(|episode| episode.episode)
            .collect())
    }

    async fn fetch_volumes(&self, store_product_key: &str) -> Result<Vec<Variant>, SourceError> {
        let result: ApiResponse<dto::VolumeResponse> = self
            .get_json_any(format!(
                "{API_URL}/store/products/{store_product_key}/variants/v3?order=desc&view_type=product_detail"
            ))
            .await?;
        Ok(result.data.variants)
    }

    async fn fetch_product(&self, store_product_key: &str) -> Result<ProductResponse, SourceError> {
        let result: ApiResponse<ProductResponse> = self
            .get_json_any(format!("{API_URL}/store/products/v2/{store_product_key}"))
            .await?;
        Ok(result.data)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.hides_locked();
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("ロックされた話を非表示".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    async fn fetch_shuffle_salt(
        &self,
        scripts: &[String],
        referer: &str,
    ) -> Result<String, SourceError> {
        for script in scripts.iter().rev() {
            let response = self
                .net
                .send(Request::get(script.clone()).header("Referer", referer))
                .await?
                .success()?;
            let code = response.text();
            if let Some(salt) = SHUFFLE_SALT_RE
                .as_ref()
                .and_then(|regex| regex.captures(&code))
                .and_then(|captures| captures.get(1))
            {
                return Ok(salt.as_str().to_owned());
            }
        }
        Err(SourceError::Other(SCRIPT_ERROR.to_owned()))
    }

    async fn fetch_shuffled(
        &self,
        url: &str,
        shuffle: &grid::GridShuffle,
    ) -> Result<Fetched, SourceError> {
        let mut bare = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        bare.set_fragment(None);
        let request =
            Self::api_request(bare.to_string()).header(GRID_KEY_HEADER, shuffle.key.clone());
        let response = self.net.send(request).await?.success()?;
        let image = image::load_from_memory(&response.body).map_err(|_error| {
            SourceError::Other("画像を読み込めませんでした。再試行してください。".to_owned())
        })?;
        let unshuffled = grid::unshuffle(&image.to_rgba8(), shuffle);
        let mut body = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut body, JPEG_QUALITY);
        encoder
            .encode_image(&DynamicImage::ImageRgba8(unshuffled).to_rgb8())
            .map_err(|error| {
                SourceError::Other(format!("Could not encode unshuffled image: {error}"))
            })?;
        Ok(Fetched {
            content_type: "image/jpeg".to_owned(),
            body,
        })
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::api_request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn base_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: HEADER_SEARCH.to_owned(),
        },
        Filter::Header {
            name: HEADER_ONE.to_owned(),
        },
        Filter::Text {
            name: "タグ検索".to_owned(),
            default: String::new(),
        },
    ]
}

fn filter_list(categories: &[String]) -> Vec<Filter> {
    let mut filters = base_filters();
    if !categories.is_empty() {
        filters.push(Filter::Select {
            name: "カテゴリー".to_owned(),
            values: categories.to_vec(),
            default: 0,
        });
    }
    filters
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

fn time_and_hash(salt: &str, now: i64) -> (String, String) {
    let shifted = now.saturating_add(9 * 60 * 60 * 1000);
    let time = chrono::DateTime::from_timestamp_millis(shifted).map_or_else(String::new, |date| {
        date.format("%Y-%m-%dT%H:%M:%S+09:00").to_string()
    });
    let digest = Sha256::digest(format!("{time}{salt}").as_bytes());
    let mut hash = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _formatted = std::fmt::Write::write_fmt(&mut hash, format_args!("{byte:02x}"));
    }
    (time, hash)
}

fn extract_salt(html: &str) -> Option<String> {
    let marker = html.find("id=\"__NEXT_DATA__\"")?;
    let start = marker + html[marker..].find('>')? + 1;
    let end = start + html[start..].find("</script>")?;
    let value: serde_json::Value = serde_json::from_str(&html[start..end]).ok()?;
    find_key(&value, "salt")
}

fn find_key(value: &serde_json::Value, key: &str) -> Option<String> {
    match value {
        serde_json::Value::Object(map) => map
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .or_else(|| map.values().find_map(|value| find_key(value, key))),
        serde_json::Value::Array(items) => items.iter().find_map(|item| find_key(item, key)),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => None,
    }
}

fn chunk_script_urls(html: &str, document_url: &str) -> Result<Vec<String>, SourceError> {
    let base = Url::parse(document_url).map_err(|error| SourceError::Other(error.to_string()))?;
    let scripts = Selector::parse("script[src*='/_next/static/chunks/']")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error:?}")))?;
    let doc = Html::parse_document(html);
    Ok(doc
        .select(&scripts)
        .filter_map(|script| script.attr("src"))
        .filter_map(|src| base.join(src).ok())
        .map(String::from)
        .collect())
}

fn has_letters(value: &str) -> bool {
    value.chars().any(char::is_alphabetic)
}

#[async_trait]
impl Source for Pixivcomic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(filter_list(&categories));
        }
        let _preload = self.load_categories().await;
        let mut filters = base_filters();
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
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
            && let PrefValue::Bool(hide) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hide;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let count = PAGE_SIZE * page;
        let result: ApiResponse<PopularResponse> = self
            .get_json(format!(
                "{API_URL}/rankings/popularity?label={}&count={count}",
                query_encode("総合")
            ))
            .await?;
        let ranking = result.data.ranking;
        let has_next_page = usize::try_from(count).is_ok_and(|count| ranking.len() >= count);
        Ok(MangasPage {
            mangas: ranking.iter().map(Ranking::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(format!("{API_URL}/works/recent_updates/v2?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let tag = filters
                .iter()
                .find(|change| change.position == 2)
                .and_then(|change| change.text_state.as_deref())
                .map(str::trim)
                .map(|tag| tag.strip_prefix('#').unwrap_or(tag))
                .filter(|tag| !tag.is_empty());
            if let Some(tag) = tag {
                return self
                    .series_page(format!(
                        "{API_URL}/tags/{}/works/v2?page={page}",
                        query_encode(tag)
                    ))
                    .await;
            }
            let categories = self.cached_categories().unwrap_or_default();
            let index = filters
                .iter()
                .find(|change| change.position == 3)
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .unwrap_or_default();
            let category = categories.get(index).map_or("", String::as_str);
            return self
                .series_page(format!(
                    "{API_URL}/categories/{}/works?page={page}",
                    query_encode(category)
                ))
                .await;
        }

        let serial: ApiResponse<SeriesResponse> = self
            .get_json(format!(
                "{API_URL}/works/search/v2/{}?page={page}",
                query_encode(query)
            ))
            .await?;
        let store: ApiResponse<StoreSearchResponse> = self
            .get_json(format!(
                "{API_URL}/store/search/v2/{}?page={page}",
                query_encode(query)
            ))
            .await?;
        let serial = serial.data;
        let store = store.data;
        let has_next_page = serial.has_next_page() || store.has_next_page();
        let mut mangas: Vec<SManga> = serial
            .official_works
            .iter()
            .map(OfficialWork::to_smanga)
            .collect();
        mangas.extend(store.products.iter().map(Product::to_smanga));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if manga.memo.get("store").and_then(serde_json::Value::as_str) == Some("1") {
            let product = self.fetch_product(&manga.url).await.map_err(|_error| {
                SourceError::Other(
                    "Log in via WebView and enable R-18 content at https://www.pixiv.net/settings/viewing"
                        .to_owned(),
                )
            })?;
            let mut updated = product.product.to_smanga();
            updated.initialized = true;
            let hide_locked = self.hides_locked();
            let chapters = product
                .variants
                .iter()
                .filter(|variant| !hide_locked || !variant.is_locked())
                .map(Variant::to_schapter)
                .collect();
            return Ok(MangaUpdate {
                manga: updated,
                chapters,
                related: None,
            });
        }

        let official = self.fetch_official_work(&manga.url).await?;
        let mut details = if fetch_details {
            official.to_smanga()
        } else {
            manga
        };
        if fetch_details {
            details.initialized = true;
        }
        let chapters = if fetch_chapters {
            let hide_locked = self.hides_locked();
            let mut list = self
                .fetch_episodes(&official.id.to_string())
                .await?
                .iter()
                .filter(|episode| !hide_locked || !episode.is_locked())
                .map(dto::Episode::to_schapter)
                .collect::<Vec<_>>();
            let key = official.store_product_key.unwrap_or_default();
            if !key.is_empty() {
                let volumes = self.fetch_volumes(&key).await.unwrap_or_default();
                list.extend(
                    volumes
                        .iter()
                        .filter(|variant| !hide_locked || !variant.is_locked())
                        .map(Variant::to_schapter),
                );
            }
            list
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
        let manga_url = manga.map(|manga| {
            if manga.memo.get("store").and_then(serde_json::Value::as_str) == Some("1") {
                format!("{BASE_URL}/store/products/{}", manga.url)
            } else {
                format!("{BASE_URL}/works/{}", manga.url)
            }
        });
        Ok((
            manga_url,
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<SPage>, SourceError> {
        if has_letters(&chapter.url) {
            return Err(SourceError::Unsupported);
        }
        let viewer = self
            .net
            .send(Self::api_request(format!(
                "{BASE_URL}/viewer/stories/{}",
                chapter.url
            )))
            .await?
            .success()?;
        let html = viewer.text();
        let document_url = viewer.url.clone();
        let salt = extract_salt(&html).unwrap_or_default();
        let (time, hash) = time_and_hash(&salt, (self.now)());
        let request = Self::api_request(format!("{API_URL}/episodes/{}/read_v4", chapter.url))
            .header("X-Client-Time", time)
            .header("X-Client-Hash", hash);
        let response = self.net.send(request).await?.success()?;
        let result: ApiResponse<ViewerResponse> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))?;
        let Some(pages) = result
            .data
            .reading_episode
            .pages
            .filter(|pages| !pages.is_empty())
        else {
            return Err(SourceError::Other(READER_LOCKED.to_owned()));
        };
        let shuffle_salt = if pages.iter().any(|page| page.key.is_some()) {
            let scripts = chunk_script_urls(&html, &document_url)?;
            Some(self.fetch_shuffle_salt(&scripts, &document_url).await?)
        } else {
            None
        };
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| SPage {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(match (&page.key, &shuffle_salt) {
                    (Some(key), Some(salt)) => {
                        format!("{}#{}:{key}:{salt}", page.url, page.grid_size)
                    }
                    _ => page.url.clone(),
                }),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &SPage) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &SPage,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = match grid::parse_fragment(&url) {
            Some(shuffle) => self.fetch_shuffled(&url, &shuffle).await?,
            None => self.fetch_file(&url).await?,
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

fn chapter_url(chapter: &SChapter) -> String {
    if has_letters(&chapter.url) {
        format!("{BASE_URL}/store/viewers/{}/master", chapter.url)
    } else {
        format!("{BASE_URL}/viewer/stories/{}", chapter.url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_use_the_jst_formatted_time() {
        let (time, hash) = time_and_hash("salt", 1_796_611_969_012);
        assert_eq!(time, "2026-12-07T11:52:49+09:00");
        assert_eq!(hash.len(), 64);
    }

    #[test]
    fn salts_are_read_from_the_next_data_script() {
        let html = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"salt":"abc"}}}</script>"#;
        assert_eq!(extract_salt(html).as_deref(), Some("abc"));
    }

    #[test]
    fn chapter_urls_switch_on_letters_in_the_id() {
        let episode = SChapter {
            url: "256498".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&episode),
            "https://comic.pixiv.net/viewer/stories/256498"
        );
        let sku = SChapter {
            url: "abcdef".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&sku),
            "https://comic.pixiv.net/store/viewers/abcdef/master"
        );
    }
}
