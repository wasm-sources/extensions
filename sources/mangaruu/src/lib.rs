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
use base64::engine::general_purpose::STANDARD_NO_PAD;
use chrono::DateTime;
use ctr::Ctr128BE;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::descramble::descramble_image;
use crate::dto::{
    CatalogDto, ChapterPageDto, ConfigDto, GenreDto, ListingDto, MangaPageDto, ManifestDto,
    ManifestEntryDto, RankingDto,
};
use crate::filters::{Genre, build_filter_list, selected_genre, selected_list_path};
use crate::nextjs::extract_nextjs_response;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 666_279_889_019_994_075;
const SOURCE_NAME: &str = "Mangaruu";
const SOURCE_LANG: &str = "ja";
const BASE_URL: &str = "https://mangaruu.com";
const PREF_ADULT: &str = "show_adult";
const MANIFEST_KEY: &[u8] = b"/fuCkYou!!!";
const IMAGE_KEY: &[u8] = b"202508055d0db38bae2e86cc41649f90";
const CANVA2: &str = "canva2";

pub struct Mangaruu {
    info: SourceInfo,
    net: Net,
    show_adult: AtomicBool,
    api_image: Mutex<Option<String>>,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl Mangaruu {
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
            net,
            show_adult: AtomicBool::new(false),
            api_image: Mutex::new(None),
            genres: Mutex::new(None),
        }
    }

    fn show_adult(&self) -> bool {
        self.show_adult.load(Ordering::Relaxed)
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/genres.json")))
            .await?
            .success()?;
        let mut raw: Vec<GenreDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid genres payload: {error}")))?;
        raw.retain(|genre| !genre.slug.is_empty());
        raw.sort_by_key(|a| std::cmp::Reverse(a.total));
        let genres = raw
            .into_iter()
            .map(|genre| Genre {
                name: genre.name,
                slug: genre.slug,
                id: genre.id,
                total: genre.total,
            })
            .collect();
        *self
            .genres
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(genres);
        Ok(())
    }

    async fn get_api_image(&self) -> Result<String, SourceError> {
        let cached = self
            .api_image
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/config.json")))
            .await?
            .success()?;
        let config: ConfigDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid config payload: {error}")))?;
        *self
            .api_image
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(config.api_image.clone());
        Ok(config.api_image)
    }

    async fn get_ranking(&self, path: &str) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/{path}")))
            .await?
            .success()?;
        let ranking: RankingDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid ranking payload: {error}")))?;
        let items = if self.show_adult() {
            ranking.manga18s
        } else {
            ranking.mangas
        };
        Ok(MangasPage {
            mangas: items.iter().map(dto::MangaDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn get_listing(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = BASE_URL.to_owned();
        if path.is_empty() && page <= 1 {
            url.push('/');
        } else {
            if !path.is_empty() {
                url.push('/');
                url.push_str(path);
            }
            if page > 1 {
                url.push_str("/page/");
                url.push_str(&page.to_string());
            }
        }
        let response = self.net.send(Request::get(url)).await?.success()?;
        let value = extract_nextjs_response(content_type(&response), &response.text(), &|el| {
            el.as_object()
                .is_some_and(|obj| obj.contains_key("results") && obj.contains_key("pagination"))
        })?
        .ok_or_else(|| SourceError::Other("missing listing payload".to_owned()))?;
        let listing: ListingDto = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid listing payload: {error}")))?;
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
        let mut entries = Vec::new();
        let mut page = 1usize;
        loop {
            let response = self
                .net
                .send(Request::get(format!("{BASE_URL}/mangas_{page}.json")))
                .await?;
            if !(200..300).contains(&response.code) {
                break;
            }
            let catalog: CatalogDto = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(format!("invalid catalog payload: {error}")))?;
            entries.extend(catalog.list);
            page += 1;
        }

        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let show_adult = self.show_adult();
        let mut matched: Vec<_> = entries
            .into_iter()
            .filter(|entry| {
                let mut text = entry.name.clone();
                if let Some(alt) = entry.alt_names.as_deref() {
                    text.push(' ');
                    text.push_str(alt);
                }
                if let Some(author) = entry.author.as_deref() {
                    text.push(' ');
                    text.push_str(author);
                }
                let lower = text.to_lowercase();
                words.iter().all(|word| lower.contains(word))
            })
            .filter(|entry| genre.is_none_or(|selected| entry.genres.contains(&selected.id)))
            .filter(|entry| show_adult || !entry.is_adult())
            .collect();
        matched.sort_by_key(|a| std::cmp::Reverse(a.views));
        Ok(MangasPage {
            mangas: matched
                .iter()
                .map(dto::CatalogEntryDto::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    fn preference_list(&self) -> Vec<Preference> {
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
impl Source for Mangaruu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_ranking("top/last7Days.json").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing("", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let cached = self.cached_genres();
        let genre = selected_genre(filters, cached.as_deref());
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
        if let Some(genres) = self.cached_genres() {
            return Ok(build_filter_list(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(build_filter_list(None))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/m/{}", manga.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let value = extract_nextjs_response(content_type(&response), &response.text(), &|el| {
            el.as_object()
                .and_then(|obj| obj.get("manga"))
                .and_then(Value::as_object)
                .is_some_and(|manga_obj| {
                    manga_obj.contains_key("slug") && manga_obj.contains_key("chapters")
                })
        })?
        .ok_or_else(|| SourceError::Other("missing manga payload".to_owned()))?;
        let dto: MangaPageDto = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid manga payload: {error}")))?;
        Ok(MangaUpdate {
            manga: dto.manga.to_smanga(),
            chapters: dto.manga.to_schapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/m/{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/c/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}/c/{}", chapter.url);
        let response = self.net.send(Request::get(chapter_url)).await?.success()?;
        let value = extract_nextjs_response(content_type(&response), &response.text(), &|el| {
            el.as_object()
                .and_then(|obj| obj.get("chapter"))
                .and_then(Value::as_object)
                .is_some_and(|ch| ch.contains_key("s_id") && ch.contains_key("_b"))
        })?
        .ok_or_else(|| SourceError::Other("missing chapter payload".to_owned()))?;
        let page_dto: ChapterPageDto = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid chapter payload: {error}")))?;
        let data = page_dto.chapter;

        let timestamp = DateTime::parse_from_rfc3339(&data.updated_at)
            .map_err(|error| SourceError::Other(format!("invalid updated_at: {error}")))?
            .timestamp_millis();
        let mut manifest_url = Url::parse(&self.get_api_image().await?)
            .map_err(|error| SourceError::Other(format!("invalid apiImage URL: {error}")))?;
        manifest_url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("cannot modify apiImage path".to_owned()))?
            .pop_if_empty()
            .push(&data.manga.id.to_string())
            .push(&format!("{}.json", data.id));
        manifest_url
            .query_pairs_mut()
            .append_pair("t", &timestamp.to_string());

        let manifest_resp = self
            .net
            .send(Request::get(manifest_url.to_string()))
            .await?
            .success()?;
        let manifest_dto: ManifestDto = serde_json::from_str(&manifest_resp.text())
            .map_err(|error| SourceError::Other(format!("invalid manifest payload: {error}")))?;
        let mut manifest_bytes = decode_base64_url(&manifest_dto.d)?;
        xor_in_place(&mut manifest_bytes, MANIFEST_KEY);
        let manifest_text = String::from_utf8(manifest_bytes)
            .map_err(|error| SourceError::Other(format!("invalid manifest utf-8: {error}")))?;
        let mut entries: Vec<ManifestEntryDto> =
            serde_json::from_str(manifest_text.trim_end_matches('\0')).map_err(|error| {
                SourceError::Other(format!("invalid manifest entries: {error}"))
            })?;
        entries.sort_by(|a, b| a.order.total_cmp(&b.order));

        let fragment = (data.mode == CANVA2).then(|| format!("{CANVA2}={}", data.id));
        let key = decode_hex(&data.uuid)?;
        let image_host = Url::parse(&data.image_host)
            .map_err(|error| SourceError::Other(format!("invalid image host URL: {error}")))?;

        let mut pages = Vec::with_capacity(entries.len());
        for (index, entry) in entries.into_iter().enumerate() {
            let mut raw = decode_base64_url(&entry.b)?;
            xor_in_place(&mut raw, IMAGE_KEY);
            if raw.len() < 16 {
                return Err(SourceError::Other(
                    "encrypted image path too short".to_owned(),
                ));
            }
            let (iv, encrypted) = raw.split_at(16);
            let mut decrypted = encrypted.to_vec();
            aes_ctr_decrypt(&key, iv, &mut decrypted)?;
            let path = String::from_utf8(decrypted).map_err(|error| {
                SourceError::Other(format!("invalid image path utf-8: {error}"))
            })?;
            let mut image_url = image_host.clone();
            {
                let mut segments = image_url
                    .path_segments_mut()
                    .map_err(|()| SourceError::Other("cannot modify image host path".to_owned()))?;
                segments.pop_if_empty();
                for segment in path.split('/') {
                    if !segment.is_empty() {
                        segments.push(segment);
                    }
                }
            }
            image_url.set_fragment(fragment.as_deref());
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_string()),
                music_key: None,
            });
        }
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
        let raw_url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let chapter_id = Url::parse(&raw_url).ok().and_then(|parsed| {
            parsed
                .fragment()
                .and_then(|frag| frag.strip_prefix("canva2="))
                .map(str::to_owned)
        });
        let response = self.net.send(Request::get(&raw_url)).await?.success()?;
        let fetched = if let Some(id) = chapter_id {
            Fetched {
                content_type: "image/jpeg".to_owned(),
                body: descramble_image(&response.body, &id)?,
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
        Ok(self.preference_list())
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
        Ok(self.preference_list())
    }
}

fn content_type(response: &Response) -> &str {
    response.header("content-type").unwrap_or("text/html")
}

fn decode_base64_url(input: &str) -> Result<Vec<u8>, SourceError> {
    let normalized: String = input
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '=')
        .map(|ch| match ch {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    STANDARD_NO_PAD
        .decode(normalized.as_bytes())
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
        return Err(SourceError::Other("odd hex string length".to_owned()));
    }
    let mut out = Vec::with_capacity(input.len() / 2);
    for pair in input.as_bytes().as_chunks::<2>().0 {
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
        _ => Err(SourceError::Other("invalid hex digit".to_owned())),
    }
}

fn aes_ctr_decrypt(key: &[u8], iv: &[u8], data: &mut [u8]) -> Result<(), SourceError> {
    match key.len() {
        16 => {
            let mut cipher = Ctr128BE::<Aes128>::new_from_slices(key, iv)
                .map_err(|error| SourceError::Other(format!("invalid AES-128 key/iv: {error}")))?;
            cipher.apply_keystream(data);
            Ok(())
        }
        24 => {
            let mut cipher = Ctr128BE::<Aes192>::new_from_slices(key, iv)
                .map_err(|error| SourceError::Other(format!("invalid AES-192 key/iv: {error}")))?;
            cipher.apply_keystream(data);
            Ok(())
        }
        32 => {
            let mut cipher = Ctr128BE::<Aes256>::new_from_slices(key, iv)
                .map_err(|error| SourceError::Other(format!("invalid AES-256 key/iv: {error}")))?;
            cipher.apply_keystream(data);
            Ok(())
        }
        other => Err(SourceError::Other(format!(
            "unsupported AES key length: {other}"
        ))),
    }
}
