mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Mutex, OnceLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, nextjs};
use regex::Regex;
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

use crate::dto::{
    ChapterDto, DataDto, DetailsDto, GenreDto, ListDto, ReaderDto, SeriesDto, StateDto,
};
use crate::filters::{apply_filters, build_filters};

const BASE_URL: &str = "https://mangarabi.com";
const API_URL: &str = "https://api.mangarabi.com/api/v1";
const SOURCE_ID: i64 = 3_769_621_183_183_611_390;
pub(crate) const MANGA_SLUG: &str = "mangaSlug";
const TOKEN_PARAM: &str = "t";

struct Renewal {
    chapter_url: String,
    token: String,
}

pub struct Mangarabi {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
    renewal: Mutex<Option<Renewal>>,
}

impl Mangarabi {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangarabi".to_owned(),
                lang: "ar".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Mangarabi (AR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
            renewal: Mutex::new(None),
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn get_manga_list(
        &self,
        path: &str,
        page: i32,
        configure: impl FnOnce(&mut Url),
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/{path}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        configure(&mut url);
        let list: ListDto<SeriesDto> = self.get_json(url.into()).await?;
        let has_next_page = list.has_next_page();
        let mangas = list.data.into_iter().map(SeriesDto::into_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_chapter_page(
        &self,
        slug: &str,
        page: i32,
    ) -> Result<ListDto<ChapterDto>, SourceError> {
        let url = format!("{API_URL}/series/{slug}/chapters?per_page=200&page={page}");
        self.get_json(url).await
    }

    async fn get_chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let first = self.get_chapter_page(slug, 1).await?;
        let last_page = first.last_page();
        let mut chapters = Vec::new();
        for chapter in first.data {
            chapters.push(chapter.into_schapter(slug)?);
        }
        for page in 2..=last_page {
            let next = self.get_chapter_page(slug, page).await?;
            for chapter in next.data {
                chapters.push(chapter.into_schapter(slug)?);
            }
        }
        Ok(chapters)
    }

    async fn fetch_reader(&self, chapter_url: &str) -> Result<(ReaderDto, String), SourceError> {
        let response = self.net.send(Request::get(chapter_url)).await?.success()?;
        let content_type = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("text/html", |(_, value)| value.as_str());
        let reader: ReaderDto = nextjs::extract(content_type, &response.body, is_reader_payload)?;
        let html = String::from_utf8_lossy(&response.body).into_owned();
        Ok((reader, html))
    }

    async fn request_images(
        &self,
        chapter_url: &str,
        html: &str,
        chapter_id: &str,
    ) -> Result<(), SourceError> {
        let base =
            Url::parse(chapter_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let script_urls = collect_chunk_scripts(html, &base)?;
        let action_re = action_regex()?;
        let mut action_id = None;
        for script_url in script_urls.into_iter().rev() {
            let response = self.net.send(Request::get(script_url)).await?.success()?;
            let script = String::from_utf8_lossy(&response.body);
            if let Some(caps) = action_re.captures(&script)
                && let Some(found) = caps.get(1)
            {
                action_id = Some(found.as_str().to_owned());
                break;
            }
        }
        let action_id =
            action_id.ok_or_else(|| SourceError::Other("missing startChapterAction".to_owned()))?;
        let body = serde_json::to_vec(&[chapter_id])
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(chapter_url, body)
            .header("Accept", "text/x-component")
            .header("Content-Type", "application/json")
            .header("Next-Action", action_id);
        self.net.send(request).await?.success()?;
        Ok(())
    }

    async fn get_images(&self, chapter_url: &str) -> Result<Vec<String>, SourceError> {
        let (reader, html) = self.fetch_reader(chapter_url).await?;
        if !reader.state.is_idle() && !reader.state.is_working() {
            return Ok(reader.images());
        }
        if reader.state.is_idle() {
            self.request_images(chapter_url, &html, &reader.chapter_id)
                .await?;
        }
        for _ in 0..30 {
            let status_url = format!("{API_URL}/chapters/{}/status", reader.chapter_id);
            let state: DataDto<StateDto> = self.get_json(status_url).await?;
            if !state.data.is_working() {
                let (updated, _) = self.fetch_reader(chapter_url).await?;
                return Ok(updated.images());
            }
        }
        Err(SourceError::Other(
            "ما زال الموقع يجهّز هذا الفصل، أعد المحاولة بعد قليل".to_owned(),
        ))
    }

    async fn renew_token(&self, chapter_url: &str) -> Result<Option<String>, SourceError> {
        if let Ok(guard) = self.renewal.lock()
            && let Some(cached) = guard.as_ref()
            && cached.chapter_url == chapter_url
        {
            return Ok(Some(cached.token.clone()));
        }
        let images = self.get_images(chapter_url).await?;
        let Some(first) = images.first() else {
            return Ok(None);
        };
        let parsed = Url::parse(first).map_err(|error| SourceError::Other(error.to_string()))?;
        let token = parsed
            .query_pairs()
            .find(|(key, _)| key == TOKEN_PARAM)
            .map(|(_, value)| value.into_owned());
        if let Some(ref value) = token
            && let Ok(mut guard) = self.renewal.lock()
        {
            *guard = Some(Renewal {
                chapter_url: chapter_url.to_owned(),
                token: value.clone(),
            });
        }
        Ok(token)
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }
}

fn collect_chunk_scripts(html: &str, base: &Url) -> Result<Vec<String>, SourceError> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse(r#"script[src*="/chunks/"]"#)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut urls = Vec::new();
    for script in doc.select(&sel) {
        if let Some(src) = script.attr("src")
            && let Ok(joined) = base.join(src)
        {
            urls.push(joined.into());
        }
    }
    Ok(urls)
}

fn action_regex() -> Result<&'static Regex, SourceError> {
    static RE: OnceLock<Result<Regex, String>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#""(\w+)",[^"]*"startChapterAction""#).map_err(|error| error.to_string())
    })
    .as_ref()
    .map_err(|error| SourceError::Other(error.clone()))
}

fn is_reader_payload(value: &Value) -> bool {
    value.get("chapterId").is_some() && value.get("initialState").is_some()
}

fn chapter_web_url(chapter: &SChapter) -> String {
    let slug = chapter
        .memo
        .get(MANGA_SLUG)
        .and_then(Value::as_str)
        .unwrap_or_default();
    format!("{BASE_URL}/read/{slug}/{}", chapter.url)
}

fn replace_token(raw_url: &str, token: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(raw_url).map_err(|error| SourceError::Other(error.to_string()))?;
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != TOKEN_PARAM)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    {
        let mut query = url.query_pairs_mut();
        query.clear();
        for (key, value) in pairs {
            query.append_pair(&key, &value);
        }
        query.append_pair(TOKEN_PARAM, token);
    }
    Ok(url.into())
}

#[async_trait]
impl Source for Mangarabi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("series", page, |url| {
            url.query_pairs_mut().append_pair("sort", "popular");
        })
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("series", page, |_| {}).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self
                .get_manga_list("search", page, |url| {
                    url.query_pairs_mut().append_pair("q", query);
                })
                .await;
        }
        let genres = self.cached_genres();
        self.get_manga_list("series", page, |url| {
            apply_filters(url, filters, genres.as_deref());
        })
        .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.cached_genres();
        Ok(build_filters(genres.as_deref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let updated_manga = if fetch_details {
            let details: DataDto<DetailsDto> =
                self.get_json(format!("{API_URL}/series/{slug}")).await?;
            details.data.into_smanga()
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapter_list(&slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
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
            .map(|chapter| Some(chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = chapter_web_url(chapter);
        let images = self.get_images(&chapter_url).await?;
        images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| {
                let index =
                    i32::try_from(index).map_err(|error| SourceError::Other(error.to_string()))?;
                Ok(Page {
                    index,
                    url: chapter_url.clone(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let response = self.net.send(Request::get(&url)).await?;
        let fetched = if response.code == 403 && !page.url.is_empty() {
            if let Some(token) = self.renew_token(&page.url).await? {
                let renewed = replace_token(&url, &token)?;
                self.net
                    .send(Request::get(renewed))
                    .await?
                    .success()?
                    .into_fetched()
            } else {
                response.success()?.into_fetched()
            }
        } else {
            response.success()?.into_fetched()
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

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
