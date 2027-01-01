mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{
    Manifest, abs_url, jsoup_text, parse_chapters, parse_details, parse_mangas, sel,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangabahcesi.com";
const SOURCE_ID: i64 = 7_110_025_728_969_951_060;
const TYPES: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Manga", "1"),
    ("Webtoon", "2"),
    ("Manhwa", "3"),
    ("Manhua", "4"),
    ("Novel", "5"),
];
const STATUSES: &[(&str, &str)] = &[("Tümü", ""), ("Devam Ediyor", "1"), ("Tamamlandı", "0")];

pub struct MangaBahcesi {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Vec<(String, String)>>,
}

impl MangaBahcesi {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Bahçesi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Bahçesi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genres: Mutex::new(Vec::new()),
        }
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn cached_genres(&self) -> Vec<(String, String)> {
        self.genres.lock().map_or_default(|guard| guard.clone())
    }

    async fn ensure_genres(&self) -> Vec<(String, String)> {
        let existing = self.cached_genres();
        if !existing.is_empty() {
            return existing;
        }
        let Ok((doc, _)) = self.fetch_doc(&format!("{BASE_URL}/Tr/Mangalar")).await else {
            return Vec::new();
        };
        let Ok(label_sel) = sel("label.catalog-search__option") else {
            return Vec::new();
        };
        let Ok(input_sel) = sel("input[name=kategori]") else {
            return Vec::new();
        };
        let mut parsed = Vec::new();
        for label in doc.select(&label_sel) {
            if let Some(input) = label.select(&input_sel).next()
                && let Some(val) = input.attr("value")
            {
                parsed.push((jsoup_text(label), val.to_owned()));
            }
        }
        if let Ok(mut guard) = self.genres.lock() {
            (*guard).clone_from(&parsed);
        }
        parsed
    }
}

fn decrypt_page_bytes(body: &[u8], key_b64: &str) -> Result<Vec<u8>, SourceError> {
    let header = body
        .get(..37)
        .ok_or_else(|| SourceError::Other("encrypted page too short".to_owned()))?;
    let iv = header
        .get(25..37)
        .ok_or_else(|| SourceError::Other("missing iv".to_owned()))?;
    let ciphertext = body
        .get(37..)
        .ok_or_else(|| SourceError::Other("missing ciphertext".to_owned()))?;
    let clean_key: String = key_b64
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '=')
        .collect();
    let key = STANDARD_NO_PAD
        .decode(clean_key)
        .map_err(|error| SourceError::Other(format!("invalid key base64: {error}")))?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|error| SourceError::Other(format!("invalid aes key: {error}")))?;
    let nonce = Nonce::from_slice(iv);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: header,
            },
        )
        .map_err(|error| SourceError::Other(format!("aes-gcm decrypt failed: {error}")))
}

#[async_trait]
impl Source for MangaBahcesi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.ensure_genres().await;
        let mut out = vec![
            Filter::Select {
                name: "Tür".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Durum".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        if !genres.is_empty() {
            out.push(Filter::Group {
                name: "Kategoriler".to_owned(),
                filters: genres
                    .into_iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name,
                        default: false,
                    })
                    .collect(),
            });
        }
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .fetch_doc(&format!("{BASE_URL}/Tr/PopulerMangalar?page={page}"))
            .await?;
        parse_mangas(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .fetch_doc(&format!("{BASE_URL}/Tr/YeniMangalar?page={page}"))
            .await?;
        parse_mangas(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/Tr/Search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let genres = self.cached_genres();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("tur", "Manga");
            if !query.trim().is_empty() {
                pairs.append_pair("kelime", query);
            }
            let type_idx = filters
                .iter()
                .find(|c| c.position == 0)
                .and_then(|c| c.select_state)
                .and_then(|i| usize::try_from(i).ok())
                .unwrap_or(0);
            if let Some((_, val)) = TYPES.get(type_idx) {
                pairs.append_pair("mangaTuru", val);
            }
            let status_idx = filters
                .iter()
                .find(|c| c.position == 1)
                .and_then(|c| c.select_state)
                .and_then(|i| usize::try_from(i).ok())
                .unwrap_or(0);
            if let Some((_, val)) = STATUSES.get(status_idx) {
                pairs.append_pair("durum", val);
            }
            for change in filters.iter().filter(|c| c.position == 2) {
                if let Some(sub) = change.group_change.as_deref()
                    && sub.check_box_state == Some(true)
                    && let Ok(sub_pos) = usize::try_from(sub.position)
                    && let Some((_, id)) = genres.get(sub_pos)
                {
                    pairs.append_pair("kategori", id);
                }
            }
            pairs.append_pair("page", &page.to_string());
        }
        let (doc, base) = self.fetch_doc(url.as_str()).await?;
        let is_single = base.path_segments().and_then(|mut s| s.nth(1)) == Some("Manga");
        if is_single {
            return Ok(MangasPage {
                mangas: vec![parse_details(&doc, &base)?],
                has_next_page: false,
            });
        }
        parse_mangas(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let details = parse_details(&doc, &base)?;
        let chapters = if fetch_chapters {
            parse_chapters(&doc, &base, (self.now)())?
        } else {
            Vec::new()
        };
        let related = parse_mangas(&doc, &base)?.mangas;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: Some(related),
        })
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("mangabahcesi.com") {
            return Ok(false);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Ok(false);
        };
        Ok(segs.nth(1) == Some("Manga") && segs.next().is_some_and(|s| !s.is_empty()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        if parsed.host_str() != Some("mangabahcesi.com") {
            return Err(SourceError::NotFound);
        }
        let slug = {
            let Some(mut segs) = parsed.path_segments() else {
                return Err(SourceError::NotFound);
            };
            if segs.nth(1) != Some("Manga") {
                return Err(SourceError::NotFound);
            }
            let Some(s) = segs.next().filter(|s| !s.is_empty()) else {
                return Err(SourceError::NotFound);
            };
            s.to_owned()
        };
        let (doc, base) = self
            .fetch_doc(&format!("{BASE_URL}/Tr/Manga/{slug}/"))
            .await?;
        let manga = parse_details(&doc, &base)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| format!("{BASE_URL}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(format!("{BASE_URL}{}", c.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let manifest_url = {
            let (doc, base) = self.fetch_doc(&chapter_url).await?;
            let sel_reader = sel("[data-binary-manifest]")?;
            let Some(reader) = doc.select(&sel_reader).next() else {
                return Ok(Vec::new());
            };
            abs_url(&base, reader, "data-binary-manifest")
        };
        let response = self
            .net
            .send(Request::get(manifest_url).header("Referer", &chapter_url))
            .await?
            .success()?;
        let manifest: Manifest = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        manifest.to_pages(&chapter_url)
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
        let mut parsed =
            Url::parse(&raw_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let key = parsed.fragment().map(str::to_owned);
        parsed.set_fragment(None);
        let make_req = || {
            let req = Request::get(parsed.as_str());
            if page.url.is_empty() {
                req
            } else {
                req.header("Referer", &page.url)
            }
        };
        let mut response = self.net.send(make_req()).await?;
        if response.code == 403 && !page.url.is_empty() {
            let _refresh = self.net.send(Request::get(&page.url)).await?;
            response = self.net.send(make_req()).await?;
        }
        let response = response.success()?;
        let fetched = if let Some(key_b64) = key {
            let body = decrypt_page_bytes(&response.body, &key_b64)?;
            Fetched {
                content_type: "image/jpeg".to_owned(),
                body,
            }
        } else {
            response.into_fetched()
        };
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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
