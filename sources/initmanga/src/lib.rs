mod crypto;
mod date;
mod filters;
mod html;
mod parse;
mod protector;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::crypto::{aes_cbc_decrypt, decode_base64, decode_hex, passphrase_key};
use crate::filters::{
    apply_meosss_filters, apply_mgread_filters, apply_sangchanh_filters, build_filters,
    default_genre_path,
};
use crate::html::{
    attr_or_null, doc_base_url, encoded_path, object_literal, parse_selector, script_contents,
};
use crate::parse::{
    ChapterKeyRequestDto, ChapterKeyResponseDto, ChapterListDto, EncryptedPayloadDto,
    ImageKeyResponseDto, ImageVaultDto, InitMangaDataDto, build_chapters, elements_to_pages,
    extract_post_id, full_thumbnail_url, is_anime_manga, parse_advanced_filter_list,
    parse_default_genres, parse_details, parse_manga_list, parse_meosss_genres,
    parse_mgread_genres, parse_sangchanh_genres, parse_search_json, scaled_thumbnail_url,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PREF_HIDE_LOCKED_KEY: &str = "pref_hide_locked_chapters";
const PREF_OVERRIDE_BASE_URL_KEY: &str = "overrideBaseUrl";
const IMAGE_KEY_FRAGMENT: &str = "imip=";
const CHALLENGE_DELAY_MS: u64 = 500;
const MULTIPART_BOUNDARY: &str = "----InitMangaBoundary7MA4YWxkTrZu0gW";

struct PrefState {
    hide_locked: bool,
    base_url: String,
}

pub struct InitManga {
    config: Site,
    info: SourceInfo,
    net: Net,
    prefs: Mutex<PrefState>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl InitManga {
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
        let base_url = config.base_url.clone();
        Self {
            config,
            info,
            net,
            prefs: Mutex::new(PrefState {
                hide_locked: false,
                base_url,
            }),
            genres: Mutex::new(None),
        }
    }

    fn active_base_url(&self) -> String {
        self.prefs
            .lock()
            .map_or_else(|_| self.config.base_url.clone(), |p| p.base_url.clone())
    }

    fn hide_locked(&self) -> bool {
        self.prefs.lock().is_ok_and(|p| p.hide_locked)
    }

    fn base(&self) -> Result<Url, SourceError> {
        let raw = self.active_base_url();
        Url::parse(&raw).map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn list_url(&self, segments: &[&str], page: i32) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        append_paginated_path(&mut url, segments, page)?;
        Ok(url)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.active_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.active_base_url(), chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn post_process_page(&self, mut page: MangasPage) -> MangasPage {
        if self.config.has_quirk(Quirk::FilterAnime) {
            page.mangas.retain(|manga| !is_anime_manga(manga));
        }
        if self.config.has_quirk(Quirk::FullThumbnails) {
            for manga in &mut page.mangas {
                if let Some(thumb) = manga.thumbnail_url.as_deref() {
                    manga.thumbnail_url = Some(full_thumbnail_url(thumb));
                }
            }
        }
        page
    }

    async fn fetch_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_string()).await?;
        let page = parse_manga_list(&doc, &base)?;
        Ok(self.post_process_page(page))
    }

    async fn fetch_advanced_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_string()).await?;
        let page = parse_advanced_filter_list(&doc, &base)?;
        Ok(self.post_process_page(page))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segs| segs.filter(|s| !s.is_empty()).collect());
        if segments.len() < 2
            || *segments.first().ok_or(SourceError::NotFound)? != self.config.manga_url_directory
        {
            return Ok(None);
        }
        let manga = SManga {
            url: format!(
                "/{}/{}/",
                self.config.manga_url_directory,
                *segments.get(1).ok_or(SourceError::NotFound)?
            ),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    async fn get_chapter_page(
        &self,
        manga_id: &str,
        page: i32,
    ) -> Result<ChapterListDto, SourceError> {
        let mut url = self.base()?;
        url.set_path("/wp-json/initmanga/v1/chapters");
        url.query_pairs_mut()
            .append_pair("manga_id", manga_id)
            .append_pair("per_page", "50")
            .append_pair("paged", &page.to_string());
        let response = self
            .net
            .send(Request::get(url.to_string()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("failed to parse chapters json: {error}")))
    }

    async fn get_chapter_list(
        &self,
        manga_id: &str,
        manga_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let manga_path = encoded_path(manga_url)?;
        let manga_path = manga_path.trim_end_matches('/');
        let hide_locked = self.hide_locked();

        let first = self.get_chapter_page(manga_id, 1).await?;
        let total_pages = first.total_pages;
        let mut items = first.items;
        for page in 2..=total_pages {
            let next = self.get_chapter_page(manga_id, page).await?;
            items.extend(next.items);
        }
        Ok(build_chapters(items, manga_path, hide_locked, &self.config))
    }

    async fn get_protected_pages(
        &self,
        chapter_id: &str,
        data_e: &str,
        data_g: &str,
        scripts: &[String],
        chapter_url: &str,
    ) -> Result<Vec<Page>, SourceError> {
        let vault_script = scripts
            .iter()
            .find(|s| s.contains("admin-ajax") && s.contains("\"nonce\""))
            .and_then(|s| object_literal(s))
            .ok_or_else(|| SourceError::Other("missing image vault script".to_owned()))?;
        let vault: ImageVaultDto = serde_json::from_str(vault_script)
            .map_err(|error| SourceError::Other(format!("invalid image vault json: {error}")))?;
        let proof = protector::proof(&vault.tok, chapter_id)?;
        let body = build_multipart(&[
            ("action", "imip_gate_unlock"),
            ("cid", chapter_id),
            ("nonce", &vault.nonce),
            ("tok", &vault.tok),
            ("p", &proof),
            ("e", data_e),
            ("g", data_g),
        ]);
        let req = Request::post(vault.url, body)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}"),
            )
            .header("Referer", chapter_url)
            .header("X-Requested-With", "XMLHttpRequest");
        let resp = self.net.send(req).await?.success()?;
        let gate: ImageKeyResponseDto = serde_json::from_str(&resp.text())
            .map_err(|error| SourceError::Other(format!("invalid image key json: {error}")))?;
        let (key, urls) = protector::unlock(
            &gate.data.k,
            gate.data.s.as_deref(),
            &gate.data.u,
            &vault.tok,
            chapter_id,
        )?;
        let mut pages = Vec::with_capacity(urls.len());
        for (index, raw_url) in urls.into_iter().enumerate() {
            let mut parsed = Url::parse(&raw_url).map_err(|error| {
                SourceError::Other(format!("invalid protected image url {raw_url}: {error}"))
            })?;
            parsed.set_fragment(Some(&format!("{IMAGE_KEY_FRAGMENT}{key}")));
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(parsed.into()),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn fetch_chapter_key(
        &self,
        payload: &EncryptedPayloadDto,
        nonce: Option<&str>,
        chapter_url: &str,
    ) -> Result<Vec<u8>, SourceError> {
        let mut response = self
            .post_chapter_key(payload, nonce, chapter_url, "")
            .await?;
        if response.code.as_deref() == Some("imc_challenge_required")
            && let Some(token) = response.data.as_ref().and_then(|d| d.token.as_deref())
        {
            sleep_ms(CHALLENGE_DELAY_MS).await;
            response = self
                .post_chapter_key(payload, nonce, chapter_url, token)
                .await?;
        }
        let Some(key_hex) = response.key else {
            let message = match response.code.as_deref() {
                Some("imc_rate_limited") => "Loading too quickly, wait a bit and retry".to_owned(),
                Some(code) => format!("Open the chapter in WebView ({code})"),
                None => "Open the chapter in WebView".to_owned(),
            };
            return Err(SourceError::Other(message));
        };
        decode_hex(&key_hex)
    }

    async fn post_chapter_key(
        &self,
        payload: &EncryptedPayloadDto,
        nonce: Option<&str>,
        chapter_url: &str,
        challenge_token: &str,
    ) -> Result<ChapterKeyResponseDto, SourceError> {
        let mut current_nonce = nonce.filter(|s| !s.is_empty());
        loop {
            let body = ChapterKeyRequestDto {
                chapter_id: payload
                    .cid
                    .ok_or_else(|| SourceError::Other("missing chapter cid".to_owned()))?,
                epoch: payload
                    .e
                    .ok_or_else(|| SourceError::Other("missing chapter epoch".to_owned()))?,
                grant: payload
                    .g
                    .clone()
                    .ok_or_else(|| SourceError::Other("missing chapter grant".to_owned()))?,
                verdict: "pass",
                score: 0,
                codes: Vec::new(),
                challenge_token: challenge_token.to_owned(),
            };
            let json = serde_json::to_vec(&body).map_err(|error| {
                SourceError::Other(format!("failed to encode key body: {error}"))
            })?;
            let url = format!(
                "{}/wp-json/initmanga/v1/chapter-key",
                self.active_base_url()
            );
            let mut req = Request::post(url, json)
                .header("Content-Type", "application/json; charset=utf-8")
                .header("Referer", chapter_url)
                .header("X-Requested-With", "XMLHttpRequest");
            if let Some(nonce_val) = current_nonce {
                req = req.header("X-WP-Nonce", nonce_val);
            }
            let response = self.net.send(req).await?;
            if !is_json_response(&response) {
                return Err(SourceError::Http {
                    code: response.code,
                });
            }
            let parsed: ChapterKeyResponseDto =
                serde_json::from_str(&response.text()).map_err(|error| {
                    SourceError::Other(format!("invalid chapter key json: {error}"))
                })?;
            if current_nonce.is_none()
                || parsed.code.as_deref() != Some("rest_cookie_invalid_nonce")
            {
                return Ok(parsed);
            }
            current_nonce = None;
        }
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let genres = if self.config.has_quirk(Quirk::MgreadAdvancedFilter) {
            let url = format!("{}/advanced-filter/", self.active_base_url());
            let (doc, _) = self.get_doc(url).await?;
            parse_mgread_genres(&doc)?
        } else if self.config.has_quirk(Quirk::MeosssAdvancedFilter) {
            let url = format!("{}/bo-loc-nang-cao/", self.active_base_url());
            let (doc, _) = self.get_doc(url).await?;
            parse_meosss_genres(&doc)?
        } else if self.config.has_quirk(Quirk::SangChanhAdvancedFilter) {
            let url = format!("{}/bo-loc-nang-cao/", self.active_base_url());
            let (doc, _) = self.get_doc(url).await?;
            parse_sangchanh_genres(&doc)?
        } else {
            let url = self.list_url(&[&self.config.manga_url_directory], 1)?;
            let (doc, base) = self.get_doc(url.to_string()).await?;
            parse_default_genres(&doc, &base)?
        };
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let mut prefs = Vec::new();
        if self.config.custom_base_url {
            let (title, dialog_message) = if self.config.lang == "vi" {
                ("Tên miền tự chọn", "Bỏ trống để sử dụng giá trị mặc định")
            } else {
                ("Custom Base URL", "Leave blank to use the default URL.")
            };
            let current = self.active_base_url();
            prefs.push(Preference::EditTextPreference {
                key: Some(PREF_OVERRIDE_BASE_URL_KEY.to_owned()),
                title: Some(title.to_owned()),
                summary: Some(current.clone()),
                visible: true,
                enabled: true,
                current_value: Some(current.clone()),
                default: Some(self.config.base_url.clone()),
                dialog_title: Some(title.to_owned()),
                dialog_message: Some(dialog_message.to_owned()),
                text: Some(current),
            });
        }
        let hide_title = if self.config.lang == "tr" {
            "Kilitli bölümleri gizle"
        } else {
            "Hide locked chapters"
        };
        prefs.push(Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED_KEY.to_owned()),
            title: Some(hide_title.to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked()),
            default: false,
        });
        prefs
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn append_paginated_path(url: &mut Url, segments: &[&str], page: i32) -> Result<(), SourceError> {
    let page_str = page.to_string();
    let mut path = url
        .path_segments_mut()
        .map_err(|()| SourceError::Other("cannot build a path for the base url".to_owned()))?;
    path.pop_if_empty();
    for seg in segments {
        path.push(seg);
    }
    if page > 1 {
        path.push("page");
        path.push(&page_str);
    }
    path.push("");
    Ok(())
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn sanitize_custom_url(input: &str, default_url: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Some(default_url.to_owned());
    }
    let parsed = absolute_url(trimmed)?;
    let host = parsed.host_str()?;
    let scheme = parsed.scheme();
    let port_str = match (scheme, parsed.port()) {
        ("https", Some(443)) | ("http", Some(80)) | (_, None) => String::new(),
        (_, Some(port)) => format!(":{port}"),
    };
    Some(format!("{scheme}://{host}{port_str}"))
}

fn is_json_response(response: &Response) -> bool {
    response.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type")
            && value
                .split(';')
                .next()
                .and_then(|mime| mime.split('/').nth(1))
                .is_some_and(|subtype| subtype.trim().eq_ignore_ascii_case("json"))
    })
}

fn build_multipart(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in fields {
        out.extend_from_slice(format!("--{MULTIPART_BOUNDARY}\r\n").as_bytes());
        out.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{MULTIPART_BOUNDARY}--\r\n").as_bytes());
    out
}

fn set_content_type(headers: &mut Vec<(String, String)>, value: &str) {
    for (name, val) in headers.iter_mut() {
        if name.eq_ignore_ascii_case("content-type") {
            value.clone_into(val);
            return;
        }
    }
    headers.push(("content-type".to_owned(), value.to_owned()));
}

enum PagePlan {
    Done(Vec<Page>),
    Protected {
        cid: String,
        data_e: String,
        data_g: String,
        scripts: Vec<String>,
    },
    Encrypted {
        payload: EncryptedPayloadDto,
        init_data: InitMangaDataDto,
        base: Url,
    },
}

fn plan_page_list(doc: &Html, base: Url) -> Result<PagePlan, SourceError> {
    let lock_sel = parse_selector("div.lock-card")?;
    if doc.select(&lock_sel).next().is_some() {
        return Ok(PagePlan::Done(Vec::new()));
    }
    let scripts = script_contents(doc)?;
    let gallery_sel = parse_selector("div.imip-protected-gallery")?;
    if let Some(gallery) = doc.select(&gallery_sel).next() {
        return Ok(PagePlan::Protected {
            cid: gallery.attr("data-cid").unwrap_or_default().to_owned(),
            data_e: attr_or_null(gallery, "data-e").unwrap_or_else(|| "0".to_owned()),
            data_g: gallery.attr("data-g").unwrap_or_default().to_owned(),
            scripts,
        });
    }
    let payload_literal = scripts
        .iter()
        .find(|s| s.contains("\"ciphertext\""))
        .and_then(|s| object_literal(s));
    let Some(payload_literal) = payload_literal else {
        let plain_sel =
            parse_selector("div#chapter-content > img, div#chapter-content canvas[data-enc]")?;
        return Ok(PagePlan::Done(elements_to_pages(
            doc.select(&plain_sel),
            &base,
        )?));
    };
    let payload: EncryptedPayloadDto = serde_json::from_str(payload_literal)
        .map_err(|error| SourceError::Other(format!("invalid encrypted payload: {error}")))?;
    let init_literal = scripts
        .iter()
        .find(|s| s.contains("\"decryption_key\""))
        .and_then(|s| object_literal(s))
        .ok_or_else(|| SourceError::Other("missing initMangaData script".to_owned()))?;
    let init_data: InitMangaDataDto = serde_json::from_str(init_literal)
        .map_err(|error| SourceError::Other(format!("invalid initMangaData json: {error}")))?;
    Ok(PagePlan::Encrypted {
        payload,
        init_data,
        base,
    })
}

#[cfg(target_arch = "wasm32")]
fn sleep_ms(ms: u64) -> std::future::Ready<()> {
    std::thread::sleep(Duration::from_millis(ms));
    std::future::ready(())
}

#[cfg(not(target_arch = "wasm32"))]
async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[async_trait]
impl Source for InitManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.list_url(&[self.config.popular_slug()], page)?;
        self.fetch_manga_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.list_url(&[&self.config.latest_url_slug], page)?;
        self.fetch_manga_list(&url).await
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
        if !query.trim().is_empty() {
            let mut url = self.base()?;
            url.set_path("/wp-json/initlise/v1/search");
            url.query_pairs_mut()
                .append_pair("term", query)
                .append_pair("page", &page.to_string());
            let response = self
                .net
                .send(Request::get(url.to_string()).header("X-Requested-With", "XMLHttpRequest"))
                .await?
                .success()?;
            let mangas = parse_search_json(&response.text())?;
            return Ok(self.post_process_page(mangas));
        }
        let genres = self.cached_genres().unwrap_or_default();
        if self.config.has_quirk(Quirk::MgreadAdvancedFilter) {
            let mut url = self.list_url(&["advanced-filter"], page)?;
            apply_mgread_filters(&mut url, filters, &genres);
            return self.fetch_advanced_list(&url).await;
        }
        if self.config.has_quirk(Quirk::MeosssAdvancedFilter) {
            let mut url = self.list_url(&["bo-loc-nang-cao"], page)?;
            apply_meosss_filters(&mut url, filters, &genres);
            return self.fetch_advanced_list(&url).await;
        }
        if self.config.has_quirk(Quirk::SangChanhAdvancedFilter) {
            let mut url = self.list_url(&["bo-loc-nang-cao"], page)?;
            apply_sangchanh_filters(&mut url, filters, &genres);
            return self.fetch_advanced_list(&url).await;
        }
        let mut url = if let Some(path) = default_genre_path(filters, &genres) {
            let mut resolved = self.base()?.join(&path).map_err(|error| {
                SourceError::Other(format!("invalid genre path {path}: {error}"))
            })?;
            append_paginated_path(&mut resolved, &[], page)?;
            resolved
        } else {
            self.list_url(&[&self.config.manga_url_directory], page)?
        };
        if !url.path().ends_with('/') {
            url.set_path(&format!("{}/", url.path()));
        }
        self.fetch_manga_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.cached_genres().is_none() {
            let _preload = self.load_genres().await;
            return Ok(build_filters(&self.config, None));
        }
        let genres = self.cached_genres().unwrap_or_default();
        Ok(build_filters(&self.config, Some(&genres)))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let hide_pos = usize::from(self.config.custom_base_url);
        if self.config.custom_base_url && position == 0 {
            if let PrefValue::Text(raw) = value
                && let Some(sanitized) = sanitize_custom_url(&raw, &self.config.base_url)
                && let Ok(mut guard) = self.prefs.lock()
            {
                guard.base_url = sanitized;
            }
        } else if position == hide_pos
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.prefs.lock()
        {
            guard.hide_locked = val;
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = self.manga_url(&manga);
        let cached_post_id = manga
            .memo
            .get("postId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let (details, manga_id) = if fetch_details || cached_post_id.is_none() {
            let (doc, base) = self.get_doc(manga_url.clone()).await?;
            let post_id = extract_post_id(&doc)?;
            let mut details = if fetch_details {
                let mut parsed = parse_details(&doc, &base, &self.config)?;
                parsed.url = manga.url;
                parsed.initialized = true;
                parsed
            } else {
                manga
            };
            details.memo.insert(
                "postId".to_owned(),
                serde_json::Value::String(post_id.clone()),
            );
            (details, if fetch_chapters { Some(post_id) } else { None })
        } else {
            (manga, if fetch_chapters { cached_post_id } else { None })
        };
        let chapter_list = if let Some(manga_id) = manga_id {
            self.get_chapter_list(&manga_id, &manga_url).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters.iter().map(|c| Some(self.chapter_url(c))).collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = self.chapter_url(chapter);
        let plan = {
            let (doc, base) = self.get_doc(chapter_url.clone()).await?;
            plan_page_list(&doc, base)?
        };
        match plan {
            PagePlan::Done(pages) => Ok(pages),
            PagePlan::Protected {
                cid,
                data_e,
                data_g,
                scripts,
            } => {
                self.get_protected_pages(&cid, &data_e, &data_g, &scripts, &chapter_url)
                    .await
            }
            PagePlan::Encrypted {
                payload,
                init_data,
                base,
            } => {
                let key = if let Some(salt) = payload.salt.as_deref() {
                    passphrase_key(&init_data.decryption_key, salt)?
                } else {
                    self.fetch_chapter_key(&payload, init_data.nonce.as_deref(), &chapter_url)
                        .await?
                };
                let ciphertext = decode_base64(&payload.ciphertext)?;
                let iv = decode_hex(&payload.iv)?;
                let plaintext = aes_cbc_decrypt(&key, &iv, &ciphertext)?;
                let content = String::from_utf8(plaintext).map_err(|error| {
                    SourceError::Other(format!("invalid utf8 in chapter content: {error}"))
                })?;
                let fragment = Html::parse_fragment(&content);
                let page_sel = parse_selector("img, canvas[data-enc]")?;
                elements_to_pages(fragment.select(&page_sel), &base)
            }
        }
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
        let key = Url::parse(&raw_url).ok().and_then(|parsed| {
            parsed
                .fragment()
                .and_then(|frag| frag.strip_prefix(IMAGE_KEY_FRAGMENT))
                .map(str::to_owned)
        });
        let fetched = if let Some(key) = key {
            let mut clean = Url::parse(&raw_url)
                .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
            clean.set_fragment(None);
            let mut response = self
                .net
                .send(Request::get(clean.to_string()))
                .await?
                .success()?;
            let (decrypted, content_type) = protector::decrypt(&response.body, &key)?;
            response.body = decrypted;
            if let Some(ct) = content_type {
                set_content_type(&mut response.headers, ct);
            }
            response.into_fetched()
        } else {
            self.fetch_to_file(&raw_url).await?
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        if self.config.has_quirk(Quirk::FullThumbnails)
            && let Ok(parsed) = Url::parse(url)
            && let Some(fallback) = parsed.fragment().filter(|f| absolute_url(f).is_some())
        {
            let mut clean = parsed.clone();
            clean.set_fragment(None);
            let response = self.net.send(Request::get(clean.to_string())).await?;
            if response.code != 401 && response.code != 404 {
                return Ok(response.success()?.into_fetched());
            }
            if let Some(scaled) = scaled_thumbnail_url(&parsed) {
                let scaled_resp = self.net.send(Request::get(scaled.to_string())).await?;
                if (200..300).contains(&scaled_resp.code) {
                    return Ok(scaled_resp.into_fetched());
                }
            }
            return self.fetch_to_file(fallback).await;
        }
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_match_the_theme() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = InitManga::new(
            sites::site("merlinscans").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            source
                .list_url(&[source.config.popular_slug()], 1)?
                .as_str(),
            "https://merlintoon.net/seri-siralamasi/"
        );
        assert_eq!(
            source
                .list_url(&[source.config.popular_slug()], 2)?
                .as_str(),
            "https://merlintoon.net/seri-siralamasi/page/2/"
        );
        assert_eq!(
            source
                .list_url(&[&source.config.latest_url_slug], 1)?
                .as_str(),
            "https://merlintoon.net/son-guncellenenler/"
        );
        Ok(())
    }

    #[test]
    fn sanitize_custom_url_normalizes_and_resets_blank() {
        assert_eq!(
            sanitize_custom_url("", "https://siyahmelek.my").as_deref(),
            Some("https://siyahmelek.my")
        );
        assert_eq!(
            sanitize_custom_url("https://example.com:443/path", "https://siyahmelek.my").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            sanitize_custom_url("http://example.com:8080/x", "https://siyahmelek.my").as_deref(),
            Some("http://example.com:8080")
        );
        assert_eq!(
            sanitize_custom_url("not-a-url", "https://siyahmelek.my"),
            None
        );
    }

    #[tokio::test]
    async fn custom_base_url_sites_expose_override_preference_first() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = InitManga::new(sites::site("sangchanhteam").unwrap(), net, clock);
        let prefs = source.preferences().await?;
        assert_eq!(prefs.len(), 2);
        assert!(matches!(
            prefs.first().expect("expected test fixture entry"),
            Preference::EditTextPreference { key: Some(k), title: Some(t), .. }
                if k == PREF_OVERRIDE_BASE_URL_KEY && t == "Tên miền tự chọn"
        ));
        assert!(matches!(
            prefs.get(1).expect("expected test fixture entry"),
            Preference::SwitchPreference { key: Some(k), .. } if k == PREF_HIDE_LOCKED_KEY
        ));

        let updated = source
            .set_preference(0, PrefValue::Text("https://mirror.example/foo".to_owned()))
            .await?;
        assert!(matches!(
            updated.first().expect("expected test fixture entry"),
            Preference::EditTextPreference { current_value: Some(v), .. } if v == "https://mirror.example"
        ));
        Ok(())
    }
}
