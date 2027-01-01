use std::collections::HashMap;
use std::io::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use base64::Engine as _;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use flate2::Compression;
use flate2::Crc;
use flate2::write::DeflateEncoder;
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kotokotek.wixsite.com";
const SITE_PATH: &str = "/kotokot-webcomics";
const MEDIA_URL: &str = "https://static.wixstatic.com/media";

static IMAGE_URI_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""uri":"([^"]+)""#).ok());

const COMICS: &[(&str, &str, &str)] = &[
    (
        "swcensor",
        "Safeword is Handcuffs",
        "cd69cd_9fc58e0c8bda4357abd8d3df2f14b6c7~mv2.jpg",
    ),
    (
        "di-censor",
        "Demon Inside",
        "cd69cd_4a15d2e80b58401ab4e787e1025c4307~mv2.jpg",
    ),
    (
        "hccensor",
        "Handcuffs (old)",
        "cd69cd_9c9a525b647b4095ab388f7b99902381~mv2.jpg",
    ),
    (
        "gdcensor",
        "Guard Dog",
        "cd69cd_42dfa3efb91e45608e46558211b2545c~mv2.jpg",
    ),
    (
        "items-4",
        "Handcuffs remastered",
        "cd69cd_d63f6d0dd6e14695813091650315524e~mv2.jpg",
    ),
    (
        "soecensor",
        "Surprise of Eternity",
        "cd69cd_a4e59577f1f84baf93fcc3819634988c~mv2.jpg",
    ),
];

#[derive(Deserialize)]
struct ViewerModel {
    #[serde(rename = "siteFeaturesConfigs")]
    site_features_configs: SiteFeaturesConfigs,
}

#[derive(Deserialize)]
struct SiteFeaturesConfigs {
    #[serde(rename = "dynamicPages")]
    dynamic_pages: DynamicPages,
}

#[derive(Deserialize)]
struct DynamicPages {
    #[serde(rename = "prefixToRouterFetchData")]
    routers: HashMap<String, RouterFetchData>,
}

#[derive(Deserialize)]
struct RouterFetchData {
    #[serde(rename = "urlData")]
    url_data: UrlData,
    #[serde(rename = "optionsData")]
    options_data: OptionsData,
}

#[derive(Deserialize)]
struct UrlData {
    #[serde(rename = "basePath")]
    base_path: String,
    #[serde(rename = "queryParams")]
    query_params: String,
    #[serde(rename = "appDefinitionId")]
    app_definition_id: String,
}

#[derive(Deserialize)]
struct OptionsData {
    #[serde(rename = "bodyData")]
    body_data: BodyData,
}

#[derive(Deserialize)]
struct BodyData {
    #[serde(rename = "pageRoles")]
    page_roles: Value,
    #[serde(rename = "routerPrefix")]
    router_prefix: String,
    config: Value,
    #[serde(rename = "roleVariations")]
    role_variations: Value,
}

#[derive(Deserialize)]
struct AccessTokens {
    apps: HashMap<String, AppToken>,
}

#[derive(Deserialize)]
struct AppToken {
    instance: String,
}

#[derive(Deserialize)]
struct RouterResponse {
    result: RouterResult,
}

#[derive(Deserialize)]
struct RouterResult {
    data: RouterData,
}

#[derive(Deserialize)]
struct RouterData {
    items: Vec<RouterItem>,
}

#[derive(Deserialize)]
struct RouterItem {
    mediagallery: Vec<GalleryMedia>,
}

#[derive(Deserialize)]
struct GalleryMedia {
    src: String,
}

pub struct Kotokotek {
    info: SourceInfo,
    net: Net,
}

impl Kotokotek {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Kotokotek ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: 3_080_817_756_216_633_355,
                name: "Kotokotek".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn to_smanga(comic: &(&str, &str, &str)) -> SManga {
        let (slug, title, cover) = comic;
        SManga {
            url: format!("{SITE_PATH}/{slug}"),
            title: Some((*title).to_owned()),
            thumbnail_url: Some(format!("{MEDIA_URL}/{cover}")),
            ..SManga::default()
        }
    }

    async fn get_text(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    fn details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
        let heading = doc
            .select(
                &scraper::Selector::parse("main h1")
                    .map_err(|error| SourceError::Other(error.to_string()))?,
            )
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let title = crate::jsoup_text(heading);
        let title = title.strip_suffix(" episodes").unwrap_or(&title);
        let image_selector = scraper::Selector::parse("main [data-image-info]")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let thumbnail_url = doc
            .select(&image_selector)
            .next()
            .and_then(|element| element.attr("data-image-info"))
            .and_then(|info| IMAGE_URI_RE.as_ref()?.captures(info))
            .and_then(|captures| captures.get(1))
            .map(|uri| format!("{MEDIA_URL}/{}", uri.as_str()));
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title.to_owned()),
            thumbnail_url,
            author: Some("Kotokot".to_owned()),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        })
    }

    fn chapters(doc: &Html, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let selector = scraper::Selector::parse(&format!("a[href*='{}/']", manga.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut seen: Vec<String> = Vec::new();
        for link in doc.select(&selector) {
            let href = link.attr("href").map_or("", str::trim);
            if href.is_empty() {
                continue;
            }
            let Ok(parsed) = Url::parse(href) else {
                continue;
            };
            let path = parsed.path().to_owned();
            if !seen.contains(&path) {
                seen.push(path);
            }
        }
        let mut chapters: Vec<SChapter> = seen
            .into_iter()
            .map(|path| {
                let slug = path.rsplit('/').next().unwrap_or_default();
                let name = slug.replace('-', " ");
                let mut chars = name.chars();
                let name = match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => name,
                };
                SChapter {
                    url: path,
                    name,
                    ..SChapter::default()
                }
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    async fn router_pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let prefix = router_prefix(&chapter.url).to_owned();
        let tokens: AccessTokens = serde_json::from_str(
            &self
                .get_text(&format!("{BASE_URL}{SITE_PATH}/_api/v1/access-tokens"))
                .await?,
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let page = self.get_text(&chapter_url).await?;
        let model: ViewerModel = {
            let doc = Html::parse_document(&page);
            let script_selector = scraper::Selector::parse("script#wix-viewer-model")
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let script = doc
                .select(&script_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing viewer model".to_owned()))?
                .text()
                .collect::<String>();
            serde_json::from_str(&script).map_err(|error| SourceError::Other(error.to_string()))?
        };
        let router = model
            .site_features_configs
            .dynamic_pages
            .routers
            .get(&prefix)
            .ok_or_else(|| SourceError::Other("missing router fetch data".to_owned()))?;
        let url = router_url(router, chapter, &chapter_url, &prefix)?;
        let authorization = tokens
            .apps
            .get(&router.url_data.app_definition_id)
            .map(|token| token.instance.clone())
            .ok_or_else(|| SourceError::Other("missing app token".to_owned()))?;
        let response = self
            .net
            .send(Request::get(url).header("Authorization", &authorization))
            .await?
            .success()?;
        let parsed: RouterResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let item = parsed
            .result
            .data
            .items
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("missing router items".to_owned()))?;
        Ok(item
            .mediagallery
            .into_iter()
            .enumerate()
            .map(|(index, media)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(media_url(&media.src)),
                music_key: None,
            })
            .collect())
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

fn router_prefix(url: &str) -> &str {
    url.strip_prefix(SITE_PATH)
        .unwrap_or(url)
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or_default()
}

fn router_url(
    router: &RouterFetchData,
    chapter: &SChapter,
    chapter_url: &str,
    prefix: &str,
) -> Result<String, SourceError> {
    let mut url_params = serde_json::Map::new();
    for pair in router.url_data.query_params.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        url_params.insert(key.to_owned(), Value::String(value.to_owned()));
    }
    let body = &router.options_data.body_data;
    let mut request_body = serde_json::Map::new();
    request_body.insert("pageRoles".to_owned(), body.page_roles.clone());
    request_body.insert(
        "routerPrefix".to_owned(),
        Value::String(body.router_prefix.clone()),
    );
    request_body.insert("config".to_owned(), body.config.clone());
    request_body.insert("roleVariations".to_owned(), body.role_variations.clone());
    request_body.insert(
        "requestInfo".to_owned(),
        json!({"env": "browser", "formFactor": "mobile"}),
    );
    request_body.insert(
        "routerSuffix".to_owned(),
        Value::String(
            chapter
                .url
                .strip_prefix(&format!("{SITE_PATH}/{prefix}"))
                .unwrap_or_default()
                .to_owned(),
        ),
    );
    request_body.insert("fullUrl".to_owned(), Value::String(chapter_url.to_owned()));
    let request = json!({"urlParams": url_params, "body": request_body});
    let payload =
        serde_json::to_string(&request).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(format!(
        "{}/pages?.r={}",
        router.url_data.base_path,
        encode_payload(&payload)?
    ))
}

fn media_url(src: &str) -> String {
    format!(
        "{MEDIA_URL}/{}",
        src.strip_prefix("wix:image://v1/")
            .unwrap_or(src)
            .split('/')
            .next()
            .unwrap_or_default()
    )
}

fn encode_payload(payload: &str) -> Result<String, SourceError> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(payload.as_bytes())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let deflated = encoder
        .finish()
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut crc = Crc::new();
    crc.update(payload.as_bytes());
    let size = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let mut compressed = vec![0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0, 0xff];
    compressed.extend_from_slice(&deflated);
    compressed.extend_from_slice(&crc.sum().to_le_bytes());
    compressed.extend_from_slice(&size.to_le_bytes());
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(compressed))
}

#[async_trait]
impl Source for Kotokotek {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: COMICS.iter().map(Self::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        Ok(MangasPage {
            mangas: COMICS
                .iter()
                .filter(|(_, title, _)| title.to_lowercase().contains(&needle))
                .map(Self::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let text = self.get_text(&format!("{BASE_URL}{}", manga.url)).await?;
        let doc = Html::parse_document(&text);
        let details = Self::details(&doc, &manga)?;
        let chapters = Self::chapters(&doc, &manga)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.router_pages(chapter).await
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
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn jsoup_text(element: scraper::ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(
            ch,
            '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'
                ..='\u{202e}' | '\u{2060}' | '\u{feff}'
        ) {
            continue;
        }
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{a0}') {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_come_from_the_path() {
        let name = "episode-9".replace('-', " ");
        let mut chars = name.chars();
        let name = chars
            .next()
            .map(|first| first.to_uppercase().collect::<String>() + chars.as_str());
        assert_eq!(name.as_deref(), Some("Episode 9"));
    }

    #[test]
    fn payloads_are_gzipped_base64_urls() {
        let encoded = encode_payload("{\"a\":1}").unwrap();
        assert!(!encoded.contains('+') && !encoded.contains('/') && !encoded.contains('='));
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .unwrap();
        assert_eq!(bytes.get(..4).unwrap(), &[0x1f, 0x8b, 0x08, 0x00]);
    }

    #[test]
    fn image_uris_are_extracted_from_the_data_attribute() {
        let captured = IMAGE_URI_RE
            .as_ref()
            .unwrap()
            .captures(r#"{"uri":"cd69cd_x~mv2.jpg","width":1}"#)
            .unwrap();
        assert_eq!(captured.get(1).unwrap().as_str(), "cd69cd_x~mv2.jpg");
    }

    #[test]
    fn comics_list_matches_the_menu_order() {
        assert_eq!(COMICS.first().unwrap().0, "swcensor");
        assert_eq!(
            Kotokotek::to_smanga(COMICS.get(4).unwrap()).url,
            "/kotokot-webcomics/items-4"
        );
        assert_eq!(
            Kotokotek::to_smanga(COMICS.get(5).unwrap())
                .title
                .as_deref(),
            Some("Surprise of Eternity")
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
