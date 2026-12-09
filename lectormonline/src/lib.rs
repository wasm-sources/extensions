#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lectorfenix.com";
const SOURCE_ID: i64 = 4_234_224_579_308_349_686;
const NAME: &str = "MangoLibreria";
const IMAGE_PROXY: &str = "https://mango-proxy-image.zincbaq.workers.dev/?url=";
const MAX_DEPTH: usize = 50;

pub struct MangoLibreria {
    info: SourceInfo,
    net: Net,
}

impl MangoLibreria {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn data_json_url(
        page: i32,
        sort: Option<&str>,
        query: Option<&str>,
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/comics/__data.json"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("x-sveltekit-invalidated", "01");
            pairs.append_pair("page", &page.to_string());
            if let Some(sort) = sort {
                pairs.append_pair("sort", sort);
            }
            if let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) {
                pairs.append_pair("q", query);
            }
        }
        Ok(url.to_string())
    }

    fn chapter_data_url(chapter: &SChapter) -> Result<String, SourceError> {
        let path = chapter.url.strip_prefix(BASE_URL).unwrap_or(&chapter.url);
        let mut url = Url::parse(&format!("{BASE_URL}{path}/__data.json"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("x-sveltekit-invalidated", "01");
        Ok(url.to_string())
    }

    fn manga_data_url(manga: &SManga) -> Result<String, SourceError> {
        let after = manga
            .url
            .split_once("/comics/")
            .map_or("", |(_, rest)| rest);
        let slug = after.split(['?', '/']).next().unwrap_or("");
        if slug.is_empty() {
            return Ok(format!("{BASE_URL}{}", manga.url));
        }
        let mut url = Url::parse(&format!("{BASE_URL}/comics/{slug}/__data.json"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("x-sveltekit-invalidated", "01");
        Ok(url.to_string())
    }

    async fn get_json(&self, url: &str) -> Result<Value, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        Ok((document, base))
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn string_of(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn int_of(value: Option<&Value>) -> Option<i64> {
    value?.as_i64()
}

fn ref_index(value: &Value) -> Option<usize> {
    value
        .as_i64()
        .and_then(|number| usize::try_from(number).ok())
}

fn resolve_ref(
    data: &[Value],
    index: usize,
    depth: usize,
    cache: &mut HashMap<usize, Value>,
) -> Value {
    if depth > MAX_DEPTH {
        return Value::Null;
    }
    if let Some(hit) = cache.get(&index) {
        return hit.clone();
    }
    let Some(slot) = data.get(index) else {
        return Value::Null;
    };
    let resolved = match slot {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, value) in map {
                let resolved_value = match ref_index(value) {
                    Some(reference) => resolve_ref(data, reference, depth + 1, cache),
                    None => value.clone(),
                };
                out.insert(key.clone(), resolved_value);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| match ref_index(item) {
                    Some(reference) => resolve_ref(data, reference, depth + 1, cache),
                    None => item.clone(),
                })
                .collect(),
        ),
        other => other.clone(),
    };
    cache.insert(index, resolved.clone());
    resolved
}

fn root_data(body: &Value) -> Option<Vec<Value>> {
    let nodes = body.get("nodes")?.as_array()?;
    for node in nodes {
        if let Some(data) = node.get("data").and_then(Value::as_array) {
            return Some(data.clone());
        }
    }
    None
}

fn list_page(body: &Value) -> MangasPage {
    let empty = MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    };
    let Some(nodes) = body.get("nodes").and_then(Value::as_array) else {
        return empty;
    };
    for node in nodes {
        let Some(data) = node.get("data").and_then(Value::as_array) else {
            continue;
        };
        let Some(root_index) = data.iter().position(|entry| {
            entry
                .as_object()
                .is_some_and(|object| object.contains_key("comics"))
        }) else {
            continue;
        };
        let mut cache = HashMap::new();
        let root = resolve_ref(data, root_index, 0, &mut cache);
        let Some(comics) = root.get("comics").and_then(Value::as_array) else {
            continue;
        };
        let page = int_of(root.get("page")).unwrap_or(1);
        let total_pages = int_of(root.get("totalPages")).unwrap_or(page);
        let mangas = comics.iter().filter_map(manga_from_object).collect();
        return MangasPage {
            mangas,
            has_next_page: page < total_pages,
        };
    }
    empty
}

fn manga_from_object(comic: &Value) -> Option<SManga> {
    let object = comic.as_object()?;
    let name = string_of(object.get("name")).filter(|name| !name.trim().is_empty())?;
    let url_path = string_of(object.get("urlPath")).filter(|path| !path.trim().is_empty())?;
    let thumbnail_url =
        string_of(object.get("urlCover")).or_else(|| string_of(object.get("coverImage")));
    Some(SManga {
        title: Some(name),
        url: url_path,
        thumbnail_url,
        ..SManga::default()
    })
}

fn chapter_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Array(items) => string_of(items.get(1)),
        other => string_of(Some(other)),
    }
}

fn instant_millis(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    DateTime::parse_from_rfc3339(text).map_or(0, |value| value.timestamp_millis())
}

fn chapter_list(body: &Value) -> Vec<SChapter> {
    let Some(data) = root_data(body) else {
        return Vec::new();
    };
    let comic_index = int_of(data.first().and_then(|entry| entry.get("comic")))
        .and_then(|index| usize::try_from(index).ok())
        .or_else(|| {
            data.iter().position(|entry| {
                entry
                    .as_object()
                    .is_some_and(|object| object.contains_key("comicScans"))
            })
        });
    let Some(comic_index) = comic_index else {
        return Vec::new();
    };
    let mut cache = HashMap::new();
    let comic = resolve_ref(&data, comic_index, 0, &mut cache);
    let Some(scans) = comic.get("comicScans").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut chapters = Vec::new();
    for scan in scans {
        let Some(scan_object) = scan.as_object() else {
            continue;
        };
        let group_name = scan_object
            .get("scanGroup")
            .and_then(Value::as_object)
            .and_then(|group| string_of(group.get("name")));
        let Some(group_chapters) = scan_object.get("chapters").and_then(Value::as_array) else {
            continue;
        };
        for chapter in group_chapters {
            let Some(object) = chapter.as_object() else {
                continue;
            };
            let Some(path) = string_of(object.get("chapterPath")) else {
                continue;
            };
            let number = string_of(object.get("chapterNumber"));
            let chapter_number = number
                .as_deref()
                .and_then(|number| number.trim().parse::<f32>().ok())
                .unwrap_or(-1.0);
            let released = instant_millis(chapter_text(object.get("releaseDate")).as_deref());
            let date_upload = if released != 0 {
                released
            } else {
                instant_millis(chapter_text(object.get("createdAt")).as_deref())
            };
            chapters.push(SChapter {
                url: path,
                name: format!("Capítulo {}", number.as_deref().unwrap_or("?")),
                chapter_number,
                date_upload,
                scanlator: group_name.clone(),
                ..SChapter::default()
            });
        }
    }
    chapters.sort_by(|left, right| {
        right
            .chapter_number
            .partial_cmp(&left.chapter_number)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    chapters
}

fn page_urls(body: &Value) -> Vec<Page> {
    let Some(data) = root_data(body) else {
        return Vec::new();
    };
    let chapter_index = int_of(data.first().and_then(|entry| entry.get("chapter")))
        .and_then(|index| usize::try_from(index).ok())
        .or_else(|| {
            data.iter().position(|entry| {
                entry.as_object().is_some_and(|object| {
                    object.contains_key("url_pages") || object.contains_key("urlPages")
                })
            })
        });
    let Some(chapter_index) = chapter_index else {
        return Vec::new();
    };
    let mut cache = HashMap::new();
    let chapter = resolve_ref(&data, chapter_index, 0, &mut cache);
    let Some(images) = chapter
        .get("url_pages")
        .or_else(|| chapter.get("urlPages"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let urls: Vec<String> = images
        .iter()
        .filter_map(|image| string_of(Some(image)))
        .filter(|url| !url.to_lowercase().contains("banner"))
        .collect();
    urls.iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url.clone()),
        })
        .collect()
}

fn parse_status(text: Option<&str>) -> i32 {
    let Some(text) = text else {
        return 0;
    };
    let upper = text.to_uppercase();
    if upper.contains("ONGOING") {
        1
    } else if upper.contains("COMPLETED") || upper.contains("FINALIZADO") {
        2
    } else if upper.contains("HIATUS") || upper.contains("PAUSA") {
        5
    } else {
        0
    }
}

fn decode_proxy_url(url: &str) -> String {
    match url.strip_prefix(IMAGE_PROXY) {
        Some(rest) => percent_decode_str(rest).decode_utf8_lossy().into_owned(),
        None => url.to_owned(),
    }
}

fn parse_details(document: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector("h1")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let thumbnail_url = document
        .select(&selector("div.relative.mx-auto img")?)
        .next()
        .map(|image| decode_proxy_url(&abs_url(base, image, "src")));
    let description = document
        .select(&selector("div.mt-6 > p")?)
        .next()
        .map(jsoup_text);
    let genre = document
        .select(&selector(r#"a[href*="genres="]"#)?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let status = parse_status(
        document
            .select(&selector("p.text-xs.uppercase")?)
            .next()
            .map(jsoup_text)
            .as_deref(),
    );
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        description,
        genre: Some(genre),
        status,
        initialized: true,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for MangoLibreria {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .get_json(&Self::data_json_url(page, Some("views"), None)?)
            .await?;
        Ok(list_page(&body))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .get_json(&Self::data_json_url(page, None, None)?)
            .await?;
        Ok(list_page(&body))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let body = if query.trim().is_empty() {
            self.get_json(&Self::data_json_url(page, Some("views"), None)?)
                .await?
        } else {
            self.get_json(&Self::data_json_url(page, None, Some(query))?)
                .await?
        };
        Ok(list_page(&body))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let (document, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
            parse_details(&document, &base, &manga)?
        } else {
            let mut details = manga.clone();
            details.initialized = true;
            details
        };
        let chapter_list = if fetch_chapters {
            chapter_list(&self.get_json(&Self::manga_data_url(&manga)?).await?)
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self.get_json(&Self::chapter_data_url(chapter)?).await?;
        Ok(page_urls(&body))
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_json_urls_match_the_site_parameters() -> Result<(), SourceError> {
        assert_eq!(
            MangoLibreria::data_json_url(1, Some("views"), None)?,
            "https://lectorfenix.com/comics/__data.json?x-sveltekit-invalidated=01&page=1&sort=views"
        );
        assert_eq!(
            MangoLibreria::data_json_url(2, None, Some(" love "))?,
            "https://lectorfenix.com/comics/__data.json?x-sveltekit-invalidated=01&page=2&q=love"
        );
        Ok(())
    }

    #[test]
    fn devalue_refs_are_resolved_once() {
        let data = vec![
            Value::Null,
            serde_json::json!({"comics": 2, "page": 3, "totalPages": 4}),
            serde_json::json!([5]),
            serde_json::json!(1),
            serde_json::json!(2),
            serde_json::json!({"name": 6, "urlPath": 7, "urlCover": 8}),
            Value::String("Title".to_owned()),
            Value::String("/comics/title".to_owned()),
            Value::Null,
        ];
        let mut cache = HashMap::new();
        let root = resolve_ref(&data, 1, 0, &mut cache);
        assert_eq!(root["page"].as_i64(), Some(1));
        assert_eq!(root["totalPages"].as_i64(), Some(2));
        let mangas = root["comics"].as_array().map_or_else(Vec::new, |comics| {
            comics.iter().filter_map(manga_from_object).collect()
        });
        assert_eq!(mangas.len(), 1);
        assert_eq!(mangas[0].url, "/comics/title");
        assert_eq!(mangas[0].title.as_deref(), Some("Title"));
        assert!(mangas[0].thumbnail_url.is_none());
    }

    #[test]
    fn dates_encode_as_arrays_are_read_as_text() {
        let value = serde_json::json!(["Date", "2026-12-02T22:17:35.964Z"]);
        assert_eq!(
            chapter_text(Some(&value)).as_deref(),
            Some("2026-12-02T22:17:35.964Z")
        );
        assert_eq!(
            instant_millis(Some("2026-12-02T22:17:35.964Z")),
            1_796_249_855_964
        );
        assert_eq!(instant_millis(None), 0);
    }

    #[test]
    fn statuses_and_proxies_are_converted() {
        assert_eq!(parse_status(Some("En emisión")), 0);
        assert_eq!(parse_status(Some("ongoing")), 1);
        assert_eq!(parse_status(Some("Finalizado")), 2);
        assert_eq!(parse_status(Some("En pausa")), 5);
        assert_eq!(parse_status(None), 0);
        assert_eq!(
            decode_proxy_url("https://lectortaurus.com/a.webp"),
            "https://lectortaurus.com/a.webp"
        );
        assert_eq!(
            decode_proxy_url(&format!(
                "{IMAGE_PROXY}https%3A%2F%2Flectortaurus.com%2Fa.webp"
            )),
            "https://lectortaurus.com/a.webp"
        );
    }
}
