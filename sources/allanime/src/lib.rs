mod options;
mod parse;
mod reader;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, RateLimit, Request};
use options::Preferences;
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::sync::{Arc, LazyLock};
use tokio::sync::RwLock;
use url::Url;

const NAME: &str = "AllManga";
const BASE: &str = "https://mkissa.to";
const PROXY: &str = "https://wp.youtube-anime.com";
const LIMIT: usize = 20;

pub struct AllManga {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    prefs: RwLock<Preferences>,
    rate: RateLimit,
}

fn error(e: impl std::fmt::Display) -> SourceError {
    SourceError::Other(e.to_string())
}

fn deep_link(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(url.host_str()?, "mkissa.to" | "allmanga.to")
    {
        return None;
    }
    let mut parts = url
        .path_segments()?
        .map(|p| percent_decode_str(p).decode_utf8_lossy());
    if !matches!(parts.next()?.as_ref(), "manga" | "read") {
        return None;
    }
    parts
        .next()
        .filter(|id| !id.is_empty())
        .map(std::borrow::Cow::into_owned)
}

fn identity(url: &str) -> Result<(&str, Option<&str>), SourceError> {
    if !url.starts_with('/') {
        return Ok((url, None));
    }
    let mut parts = url.split('/').skip(2);
    Ok((
        parts.next().ok_or_else(|| error("Missing manga ID"))?,
        parts.next(),
    ))
}

fn chapter_parts(chapter: &SChapter) -> Result<(&str, String), SourceError> {
    if chapter.url.starts_with('/') {
        return Ok((
            chapter
                .url
                .split('/')
                .nth(2)
                .ok_or_else(|| error("Missing manga ID"))?,
            chapter.url.rsplit('/').next().unwrap_or_default().into(),
        ));
    }
    Ok((
        chapter
            .memo
            .get("mangaId")
            .and_then(Value::as_str)
            .ok_or_else(|| error("Missing manga ID"))?,
        format!("chapter-{}-sub", chapter.url),
    ))
}

#[derive(Serialize)]
struct Body<'a, V> {
    query: &'a str,
    variables: V,
    #[serde(skip_serializing_if = "Option::is_none")]
    extensions: Option<reader::Extensions<'a>>,
}

fn data(mut envelope: Value) -> Result<Value, SourceError> {
    if let Some(errors) = envelope
        .pointer("/errors")
        .unwrap_or(&serde_json::Value::Null)
        .as_array()
        .filter(|v| !v.is_empty())
    {
        return Err(error(
            errors
                .iter()
                .filter_map(|e| e["message"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    if envelope
        .pointer("/data")
        .unwrap_or(&serde_json::Value::Null)
        .is_null()
    {
        return Err(error("GraphQL response is missing the 'data' field"));
    }
    Ok(envelope
        .pointer_mut("/data")
        .map_or(Value::Null, Value::take))
}

fn retry_after(message: &str) -> Option<u64> {
    regex::Regex::new(r"again in (\d+)\s*second")
        .ok()?
        .captures(message)?
        .get(1)?
        .as_str()
        .parse::<u32>()
        .ok()
        .map(u64::from)
}

impl AllManga {
    #[must_use]
    pub fn new(
        net: Net,
        webview: Arc<dyn WebView>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: 4_709_139_914_729_853_090,
                name: NAME.into(),
                lang: "en".into(),
                display_name: "AllManga (EN)".into(),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(format!("{BASE}/manga")),
            },
            net,
            webview,
            now: Arc::new(now),
            prefs: RwLock::default(),
            rate: RateLimit::default(),
        }
    }

    async fn graphql(
        &self,
        query: &str,
        variables: impl Serialize + Send,
        extensions: Option<reader::Extensions<'_>>,
    ) -> Result<Value, SourceError> {
        let request = Request::post(
            "https://api.mkissa.net/api",
            serde_json::to_vec(&Body {
                query,
                variables,
                extensions,
            })
            .map_err(error)?,
        )
        .header("Content-Type", "application/json; charset=utf-8")
        .header("x-build-id", "194")
        .header("Origin", BASE)
        .header("Referer", format!("{BASE}/"))
        .header("Accept", "*/*")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Site", "cross-site")
        .header("Sec-Fetch-Dest", "empty")
        .header("Priority", "u=1, i");
        let mut retries = 0;
        loop {
            if matches!(self.net, Net::Host(_)) {
                self.rate.wait(1, 1);
            }
            let response = self.net.send(request.clone()).await?.success()?;
            let result = data(serde_json::from_slice(&response.body).map_err(error)?);
            if let Err(SourceError::Other(message)) = &result
                && retries < 5
                && let Some(seconds) = retry_after(message)
            {
                retries += 1;
                std::thread::sleep(std::time::Duration::from_secs(seconds));
            } else {
                return result;
            }
        }
    }

    async fn details(&self, url: &str) -> Result<MangaUpdate, SourceError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Variables<'a> {
            id: &'a str,
            show_id: String,
            search: Flags,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Flags {
            from_search: bool,
            allow_adult: bool,
        }
        let (id, slug) = identity(url)?;
        if url.starts_with('/') && slug.is_none() {
            return Err(error("Missing manga slug"));
        }
        let variables = Variables {
            id,
            show_id: format!("manga@{id}"),
            search: Flags {
                from_search: true,
                allow_adult: true,
            },
        };
        let value = self
            .graphql(include_str!("update.graphql"), variables, None)
            .await?;
        parse::update(&value, id, slug)
    }

    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(id) = deep_link(url) else {
            return Ok(None);
        };
        Ok(Some(self.details(&id).await?.manga))
    }

    pub async fn related(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Variables<'a> {
            ids: Vec<&'a str>,
            search: options::Search<'a>,
            fewer_genres_search: options::Search<'a>,
            size: usize,
            translation_type: &'static str,
        }
        let ids: Vec<_> = manga
            .memo
            .get("relatedMangas")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v["mangaId"].as_str())
            .collect();
        let genres: Vec<_> = manga
            .memo
            .get("genres")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if ids.is_empty() && genres.is_empty() {
            return Ok(vec![]);
        }
        let include = !genres.is_empty();
        let mut fewer = genres.clone();
        let random = std::collections::hash_map::RandomState::new();
        fewer.sort_by_cached_key(|g| std::hash::BuildHasher::hash_one(&random, g));
        fewer.truncate(genres.len().div_ceil(2));
        let adult = self.prefs.read().await.adult;
        let variables = Variables {
            ids,
            search: options::Search::related(genres, adult),
            fewer_genres_search: options::Search::related(fewer, adult),
            size: LIMIT,
            translation_type: "sub",
        };
        let v = self
            .graphql(include_str!("related.graphql"), variables, None)
            .await?;
        let mut seen = std::collections::HashSet::new();
        [
            v.pointer("/mangasWithIds")
                .unwrap_or(&serde_json::Value::Null),
            v.pointer("/mangas/edges")
                .unwrap_or(&serde_json::Value::Null),
            v.pointer("/fewerGenresSearch/edges")
                .unwrap_or(&serde_json::Value::Null),
        ]
        .into_iter()
        .take(if include { 3 } else { 1 })
        .filter_map(Value::as_array)
        .flatten()
        .filter(|m| seen.insert(m["_id"].as_str()))
        .map(parse::card)
        .collect()
    }
}

#[async_trait]
impl Source for AllManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Variables {
            r#type: &'static str,
            size: usize,
            date_range: i32,
            page: i32,
            allow_adult: bool,
            allow_unknown: bool,
        }
        let variables = Variables {
            r#type: "manga",
            size: LIMIT,
            date_range: 0,
            page,
            allow_adult: self.prefs.read().await.adult,
            allow_unknown: false,
        };
        let data = self
            .graphql(include_str!("popular.graphql"), variables, None)
            .await?;
        parse::list(
            data.pointer("/queryPopular/recommendations")
                .unwrap_or(&serde_json::Value::Null),
            true,
        )
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let cleaned = clean_query(query);
        let variables = options::variables(page, &cleaned, filters, self.prefs.read().await.adult);
        let data = self
            .graphql(include_str!("search.graphql"), variables, None)
            .await?;
        parse::list(
            data.pointer("/mangas/edges")
                .unwrap_or(&serde_json::Value::Null),
            false,
        )
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(options::filters())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.details(&manga.url).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let url = manga
            .map(|m| identity(&m.url).map(|(id, _)| format!("{BASE}/manga/{id}?fromSearch=1")))
            .transpose()?;
        let chapters = chapters
            .iter()
            .map(|c| chapter_parts(c).map(|(id, slug)| Some(format!("{BASE}/manga/{id}/{slug}"))))
            .collect::<Result<_, _>>()?;
        Ok((url, chapters))
    }
    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|url| deep_link(&url).is_some()))
    }
    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga: self.by_url(&url).await?.ok_or(SourceError::NotFound)?,
            chapter: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(chapter).await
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
        let image = reader::image_url(&url, self.prefs.read().await.quality.as_deref())?;
        let result = self.fetch_thumbnail(&image).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(result)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(reader::image_request(url)?)
            .await?
            .success()?
            .into_fetched())
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.prefs.read().await.list())
    }
    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut prefs = self.prefs.write().await;
        match (position, value) {
            (0, PrefValue::Text(v)) if matches!(v.as_str(), "original" | "800" | "480") => {
                prefs.quality = Some(v);
            }
            (1, PrefValue::Bool(v)) => prefs.adult = v,
            _ => return Err(error("Invalid preference")),
        }
        Ok(prefs.list())
    }
}

static UNSEARCHABLE_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex pattern is valid")]
    Regex::new(r#"(?:['’]s\b|['’"&\s])+"#).expect("valid regex")
});

fn clean_query(query: &str) -> String {
    UNSEARCHABLE_REGEX.replace_all(query, " ").trim().to_owned()
}
