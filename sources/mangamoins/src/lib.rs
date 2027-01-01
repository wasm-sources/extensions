#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use tokio::sync::Mutex;
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;

const BASE_URL: &str = "https://mangamoins.com";
const API_URL: &str = "https://mangamoins.com/api/v1";
const SALT_EXPIRY: i64 = 3 * 60 * 60 * 1000;

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    total: i32,
    page: Option<i32>,
    limit: Option<i32>,
    #[serde(default)]
    data: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    title: String,
    #[serde(default)]
    cover: String,
    #[serde(rename = "mangaSlug")]
    manga_slug: Option<String>,
    slug: Option<String>,
}

impl Item {
    fn into_manga(self) -> SManga {
        let title = decode_html(&self.title);
        SManga {
            url: self
                .manga_slug
                .or(self.slug)
                .unwrap_or_else(|| slug(&title)),
            title: Some(title),
            thumbnail_url: Some(self.cover),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Details {
    info: MangaInfo,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
struct MangaInfo {
    title: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    cover: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
struct Chapter {
    slug: String,
    num: f32,
    #[serde(default)]
    title: String,
    #[serde(default)]
    time: i64,
}

impl Chapter {
    fn into_chapter(self) -> SChapter {
        let mut name = format!("Chapitre {}", self.num);
        let title = decode_html(&self.title);
        if !title.trim().is_empty() && title.to_lowercase() != name.to_lowercase() {
            name.push_str(" - ");
            name.push_str(&title);
        }
        SChapter {
            url: self.slug,
            name,
            date_upload: self.time.saturating_mul(1000),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scan {
    page_numbers: i32,
    pages_base_url: String,
}

fn slug(value: &str) -> String {
    value
        .to_lowercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

fn decode_html(text: &str) -> String {
    Html::parse_fragment(&text.replace('<', "&lt;"))
        .root_element()
        .text()
        .collect()
}

fn chapter_slug(chapter: &SChapter) -> &str {
    chapter.url.strip_prefix("/scan/").unwrap_or(&chapter.url)
}

fn parse_salts(script: &str, path: &str) -> Result<Vec<String>, regex::Error> {
    let polochon = Regex::new(r#"polochon['"]?\s*\]?\s*=\s*['"]([^'"]+)['"]"#)?;
    let strings = Regex::new(r#"['"]([^'"]*)['"]"#)?;
    let escapes = Regex::new(r"(?i)\\x([a-f0-9]{2})")?;
    let mut salts = Vec::new();
    let mut seen = HashSet::new();
    if let Some(captures) = polochon.captures(script) {
        let salt = &captures[1];
        if path.contains(salt) {
            salts.push(salt.to_owned());
            seen.insert(salt.to_owned());
        }
    }
    for captures in strings.captures_iter(script) {
        let salt = escapes.replace_all(&captures[1], |hex: &regex::Captures<'_>| {
            u8::from_str_radix(&hex[1], 16)
                .map_or_else(|_| hex[0].to_owned(), |byte| char::from(byte).to_string())
        });
        if salt.encode_utf16().count() >= 3
            && path.contains(salt.as_ref())
            && seen.insert(salt.to_string())
        {
            salts.push(salt.into_owned());
        }
    }
    salts.sort_by_key(|salt| Reverse(salt.encode_utf16().count()));
    Ok(salts)
}

pub struct MangaMoins {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    salts: Mutex<Option<(i64, Vec<String>)>>,
}

impl MangaMoins {
    #[must_use]
    pub fn new(net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            now,
            salts: Mutex::new(None),
            info: SourceInfo {
                id: 6_508_647_660_473_520_087,
                name: "MangaMoins".into(),
                lang: "fr".into(),
                supports_latest: true,
                is_configurable: false,
                display_name: "MangaMoins (FR)".into(),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<T, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/{path}"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        if !params.is_empty() {
            url.query_pairs_mut().extend_pairs(params.iter().copied());
        }
        let request = Request::get(url.as_str().replace('+', "%20"))
            .header("Accept", "application/json")
            .header("Referer", format!("{BASE_URL}/"));
        let mut response = self.net.send(request.clone()).await?;
        if response.code == 403 {
            self.net.send(Request::get(format!("{BASE_URL}/"))).await?;
            response = self.net.send(request).await?;
        }
        serde_json::from_slice(&response.success()?.body)
            .map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn list(&self, path: &str, params: &[(&str, &str)]) -> Result<MangasPage, SourceError> {
        let listing: Listing = self.json(path, params).await?;
        Ok(MangasPage {
            mangas: listing.data.into_iter().map(Item::into_manga).collect(),
            has_next_page: path != "trend"
                && i64::from(listing.page.unwrap_or(1)) * i64::from(listing.limit.unwrap_or(10))
                    < i64::from(listing.total),
        })
    }

    async fn salts(&self, path: &str) -> Vec<String> {
        let mut cache = self.salts.lock().await;
        let now = (self.now)();
        if let Some((time, salts)) = cache.as_ref()
            && now.saturating_sub(*time) < SALT_EXPIRY
        {
            return salts.clone();
        }
        let request = Request::get(format!("{BASE_URL}/includes/components/js/reader.js"))
            .header("Referer", format!("{BASE_URL}/"));
        if let Ok(response) = self
            .net
            .send(request)
            .await
            .and_then(ext_common::Response::success)
            && let Ok(salts) = parse_salts(&response.text(), path)
            && !salts.is_empty()
        {
            *cache = Some((now, salts));
        }
        cache.as_ref().map_or_else(
            || vec!["a1f".into(), "Z0_9".into()],
            |(_, salts)| salts.clone(),
        )
    }
}

#[async_trait]
impl Source for MangaMoins {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.list("trend", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("mangas", &[("page", &page.to_string()), ("limit", "20")])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let page = page.to_string();
        let mut params = vec![("page", page.as_str()), ("limit", "20")];
        if !query.is_empty() {
            params.push(("q", query));
        }
        self.list("explore", &params).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details: Details = self.json("manga", &[("manga", &slug(&manga.url))]).await?;
        let info = details.info;
        let description = decode_html(&info.description);
        let author = decode_html(&info.author);
        let status = info.status.to_lowercase();
        manga.title = Some(decode_html(&info.title));
        manga.author = Some(author.clone());
        manga.artist = Some(author);
        manga.description = (!description.trim().is_empty()).then_some(description);
        manga.status = if status.contains("en cours") {
            1
        } else if status.contains("termin") {
            2
        } else {
            0
        };
        manga.thumbnail_url = Some(info.cover);
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: details
                .chapters
                .into_iter()
                .map(Chapter::into_chapter)
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}/manga/{}", slug(&item.url))),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/scan/{}", chapter_slug(chapter))))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let scan: Scan = self
            .json("scan", &[("slug", chapter_slug(chapter))])
            .await?;
        let base = scan
            .pages_base_url
            .strip_suffix('/')
            .unwrap_or(&scan.pages_base_url);
        let segment = base.rsplit('/').next().unwrap_or_default();
        let salts = self.salts(segment).await;
        let base = salts.iter().fold(
            base.strip_suffix("_b").unwrap_or(base).to_owned(),
            |url, salt| url.replace(salt, ""),
        );
        Ok((1..=scan.page_numbers)
            .map(|number| Page {
                index: number - 1,
                image_url: Some(format!("{base}/{number:02}.webp")),
                ..Page::default()
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".into()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE_URL}/")))
            .await?
            .success()?
            .into_fetched())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
