mod descramble;
mod dto;
mod filters;
mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use aes::cipher::{KeyIvInit, StreamCipher};
use aes::{Aes128, Aes192, Aes256};
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::DateTime;
use ctr::Ctr128BE;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::descramble::descramble_image;
use crate::dto::{
    CatalogDto, ChapterPageDto, ConfigDto, GenreDto, ListingDto, MangaPageDto, ManifestDto,
    ManifestEntryDto, RankingDto,
};
use crate::filters::{Genre, build_filter_list, build_genres, selected_genre, selected_list_path};
use crate::nextjs::extract_nextjs_response;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 8_499_664_924_001_897_518;
const SOURCE_NAME: &str = "SoraRaw";
const SOURCE_LANG: &str = "ja";
const BASE_URL: &str = "https://soraraw.com";

const PREF_ADULT: &str = "show_adult";
const MANIFEST_KEY: &[u8] = b"/fuCkYou!!!";
const IMAGE_KEY: &[u8] = b"202508055d0db38bae2e86cc41649f90";

pub struct SoraRaw {
    info: SourceInfo,
    show_adult: AtomicBool,
    net: Net,
    raw_genres: Mutex<Option<Vec<GenreDto>>>,
}

impl SoraRaw {
    #[must_use]
    pub fn new(net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: SOURCE_LANG.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{SOURCE_NAME} ({})", SOURCE_LANG.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            show_adult: AtomicBool::new(false),
            net,
            raw_genres: Mutex::new(None),
        }
    }

    fn show_adult(&self) -> bool {
        self.show_adult.load(Ordering::Relaxed)
    }

    fn current_genres(&self) -> Option<Vec<Genre>> {
        let guard = self
            .raw_genres
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .as_deref()
            .map(|raw| build_genres(raw, self.show_adult()))
    }

    async fn fetch_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid JSON from {url}: {error}")))
    }

    async fn fetch_nextjs<T: DeserializeOwned>(
        &self,
        url: &str,
        predicate: &(dyn Fn(&Value) -> bool + Sync),
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let value = extract_nextjs_response(content_type(&response), &response.text(), predicate)?
            .ok_or_else(|| SourceError::Other(format!("Next.js payload not found at {url}")))?;
        serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid Next.js payload: {error}")))
    }

    async fn get_ranking(&self, path: &str) -> Result<MangasPage, SourceError> {
        let ranking: RankingDto = self.fetch_json(&format!("{BASE_URL}/{path}")).await?;
        let list = if self.show_adult() {
            ranking.manga18s
        } else {
            ranking.mangas
        };
        Ok(MangasPage {
            mangas: list.iter().map(dto::MangaDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn get_listing(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/{path}")
        } else {
            format!("{BASE_URL}/{path}/page/{page}")
        };
        let listing: ListingDto = self
            .fetch_nextjs(&url, &|el| {
                el.as_object().is_some_and(|obj| {
                    obj.contains_key("results") && obj.contains_key("pagination")
                })
            })
            .await?;
        Ok(MangasPage {
            mangas: listing
                .results
                .iter()
                .map(dto::MangaDto::to_smanga)
                .collect(),
            has_next_page: listing.has_next_page(),
        })
    }

    async fn search_catalog(
        &self,
        query: &str,
        genre: Option<&Genre>,
    ) -> Result<MangasPage, SourceError> {
        let config: ConfigDto = self.fetch_json(&format!("{BASE_URL}/config.json")).await?;
        let mut entries = Vec::new();
        for page in 1..=config.catalog_pages {
            let catalog: CatalogDto = self
                .fetch_json(&format!("{BASE_URL}/mangas_{page}.json"))
                .await?;
            entries.extend(catalog.list);
        }

        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let show_adult = self.show_adult();
        let mut matched: Vec<_> = entries
            .into_iter()
            .filter(|entry| {
                let mut parts = vec![entry.name.as_str()];
                if let Some(alt) = entry.alt_names.as_deref() {
                    parts.push(alt);
                }
                if let Some(author) = entry.author.as_deref() {
                    parts.push(author);
                }
                let text = parts.join(" ").to_lowercase();
                words.iter().all(|word| text.contains(word.as_str()))
            })
            .filter(|entry| {
                genre.is_none_or(|selected| entry.genres.iter().any(|id| selected.ids.contains(id)))
            })
            .filter(|entry| show_adult || !entry.is_adult())
            .collect();
        matched.sort_by_key(|entry| std::cmp::Reverse(entry.views));
        Ok(MangasPage {
            mangas: matched
                .iter()
                .map(dto::CatalogEntryDto::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn search_by_url(&self, url: &Url, page: i32) -> Result<Option<MangasPage>, SourceError> {
        if url.host_str() != Some("soraraw.com") {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("manga") {
            return Ok(None);
        }
        let Some(&slug) = segments.get(1) else {
            return Ok(None);
        };
        if slug.is_empty() {
            return Ok(None);
        }
        if page > 1 {
            return Ok(Some(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            }));
        }
        let stub = SManga {
            url: slug.to_owned(),
            ..SManga::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(Some(MangasPage {
            mangas: vec![update.manga],
            has_next_page: false,
        }))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_ADULT.to_owned()),
            title: Some("18+作品を表示".to_owned()),
            summary: Some(
                "サイトの18+設定と同じです（ランキングは18+版に切り替わります）".to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.show_adult()),
            default: false,
        }]
    }
}

#[async_trait]
impl Source for SoraRaw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_ranking("top/last7Days.json").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing("newest", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query)
            && let Some(result) = self.search_by_url(&url, page).await?
        {
            return Ok(result);
        }
        let genres = self.current_genres();
        let genre = genres
            .as_deref()
            .and_then(|list| selected_genre(filters, list));
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            return self.search_catalog(trimmed, genre).await;
        }
        if let Some(selected) = genre {
            return self
                .get_listing(&format!("genre/{}", selected.slug), page)
                .await;
        }
        let path = selected_list_path(filters);
        if path.starts_with("top/") {
            self.get_ranking(path).await
        } else {
            self.get_listing(path, page).await
        }
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.current_genres() {
            return Ok(build_filter_list(Some(&genres)));
        }
        if let Ok(raw) = self
            .fetch_json::<Vec<GenreDto>>(&format!("{BASE_URL}/genres.json"))
            .await
        {
            let mut guard = self
                .raw_genres
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some(raw);
        }
        Ok(build_filter_list(None))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/manga/{}", manga.url);
        let page: MangaPageDto = self
            .fetch_nextjs(&url, &|el| {
                el.as_object()
                    .and_then(|obj| obj.get("manga"))
                    .and_then(Value::as_object)
                    .is_some_and(|m| m.contains_key("slug") && m.contains_key("chapters"))
            })
            .await?;
        Ok(MangaUpdate {
            manga: page.manga.to_smanga(),
            chapters: page.manga.to_schapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/manga/{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/manga/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}/manga/{}", chapter.url);
        let page: ChapterPageDto = self
            .fetch_nextjs(&chapter_url, &|el| {
                el.as_object()
                    .and_then(|obj| obj.get("chapter"))
                    .and_then(Value::as_object)
                    .is_some_and(|c| c.contains_key("manga_id") && c.contains_key("_b"))
            })
            .await?;
        let data = page.chapter;

        let config: ConfigDto = self.fetch_json(&format!("{BASE_URL}/config.json")).await?;
        let timestamp = DateTime::parse_from_rfc3339(&data.updated_at)
            .map_err(|error| SourceError::Other(format!("invalid updated_at: {error}")))?
            .timestamp_millis();

        let mut manifest_url = Url::parse(&config.api_image)
            .map_err(|error| SourceError::Other(format!("invalid apiImage URL: {error}")))?;
        manifest_url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("apiImage URL cannot be a base".to_owned()))?
            .push(&data.manga_id.to_string())
            .push(&format!("{}.json", data.id));
        manifest_url
            .query_pairs_mut()
            .append_pair("t", &timestamp.to_string());

        let manifest_dto: ManifestDto = self.fetch_json(manifest_url.as_str()).await?;
        let mut manifest_bytes = decode_base64(&manifest_dto.d)?;
        xor_in_place(&mut manifest_bytes, MANIFEST_KEY);
        let manifest_str = String::from_utf8(manifest_bytes)
            .map_err(|error| SourceError::Other(format!("invalid manifest UTF-8: {error}")))?;
        let mut entries: Vec<ManifestEntryDto> =
            serde_json::from_str(manifest_str.trim_end_matches('\0'))
                .map_err(|error| SourceError::Other(format!("invalid manifest JSON: {error}")))?;
        entries.sort_by(|a, b| a.order.total_cmp(&b.order));

        let fragment = match data.mode.as_str() {
            "canva" => {
                let token = data
                    .token
                    .as_deref()
                    .ok_or_else(|| SourceError::Other("missing canva token".to_owned()))?;
                Some(format!("canva={}:{token}", data.id))
            }
            "canva2" => Some(format!("canva2={}", data.id)),
            _ => None,
        };
        let key = decode_hex(&data.uuid)?;
        let image_host = Url::parse(&data.image_host)
            .map_err(|error| SourceError::Other(format!("invalid image host URL: {error}")))?;

        entries
            .into_iter()
            .enumerate()
            .map(|(idx, entry)| {
                let mut raw = decode_base64(&entry.b)?;
                xor_in_place(&mut raw, IMAGE_KEY);
                if raw.len() < 16 {
                    return Err(SourceError::Other(
                        "encrypted image path too short".to_owned(),
                    ));
                }
                let (iv, cipher) = raw.split_at(16);
                let plain = aes_ctr_decrypt(&key, iv, cipher)?;
                let path = String::from_utf8(plain).map_err(|error| {
                    SourceError::Other(format!("invalid image path UTF-8: {error}"))
                })?;
                let mut url = image_host.clone();
                {
                    let mut segments = url.path_segments_mut().map_err(|()| {
                        SourceError::Other("image host cannot be a base".to_owned())
                    })?;
                    for segment in path.split('/') {
                        segments.push(segment);
                    }
                }
                url.set_fragment(fragment.as_deref());
                Ok(Page {
                    index: i32::try_from(idx).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url.to_string()),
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
        let response = self.net.send(Request::get(&raw_url)).await?.success()?;
        let fetched = if let Ok(parsed) = Url::parse(&raw_url)
            && let Some(fragment) = parsed.fragment()
            && let Some((mode, args)) = fragment.split_once('=')
            && (mode == "canva" || mode == "canva2")
        {
            Fetched {
                content_type: "image/jpeg".to_owned(),
                body: descramble_image(&response.body, mode, args)?,
            }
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

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
        {
            self.show_adult.store(enabled, Ordering::Relaxed);
        }
        Ok(self.build_preferences())
    }
}

fn content_type(response: &Response) -> &str {
    response
        .header("content-type")
        .unwrap_or("text/html; charset=utf-8")
}

fn http_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn decode_base64(input: &str) -> Result<Vec<u8>, SourceError> {
    let mut normalized: String = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    let rem = normalized.len() % 4;
    if rem != 0 {
        for _ in 0..(4 - rem) {
            normalized.push('=');
        }
    }
    STANDARD
        .decode(normalized)
        .map_err(|error| SourceError::Other(format!("base64 decode failed: {error}")))
}

fn xor_in_place(data: &mut [u8], key: &[u8]) {
    if key.is_empty() {
        return;
    }
    for (byte, &mask) in data.iter_mut().zip(key.iter().cycle()) {
        *byte ^= mask;
    }
}

fn decode_hex(input: &str) -> Result<Vec<u8>, SourceError> {
    if !input.len().is_multiple_of(2) {
        return Err(SourceError::Other("odd hex length".to_owned()));
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, SourceError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(SourceError::Other(format!("invalid hex byte: {byte}"))),
    }
}

fn aes_ctr_decrypt(key: &[u8], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, SourceError> {
    let mut buf = ciphertext.to_vec();
    match key.len() {
        16 => {
            let mut cipher = Ctr128BE::<Aes128>::new_from_slices(key, iv)
                .map_err(|error| SourceError::Other(format!("AES-128-CTR init failed: {error}")))?;
            cipher.apply_keystream(&mut buf);
        }
        24 => {
            let mut cipher = Ctr128BE::<Aes192>::new_from_slices(key, iv)
                .map_err(|error| SourceError::Other(format!("AES-192-CTR init failed: {error}")))?;
            cipher.apply_keystream(&mut buf);
        }
        32 => {
            let mut cipher = Ctr128BE::<Aes256>::new_from_slices(key, iv)
                .map_err(|error| SourceError::Other(format!("AES-256-CTR init failed: {error}")))?;
            cipher.apply_keystream(&mut buf);
        }
        len => {
            return Err(SourceError::Other(format!(
                "unsupported AES key length: {len}"
            )));
        }
    }
    Ok(buf)
}
