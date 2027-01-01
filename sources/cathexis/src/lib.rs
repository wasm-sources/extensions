#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.cathexis.world";
const SOURCE_ID: i64 = 7_733_083_042_654_784_258;
const AUTHOR: &str = "Cathexis";
const SEX_THERAPY_PATH: &str = "/sextherapy";
const MEDIA_URL: &str = "https://static.wixstatic.com/media";
const SEX_THERAPY_COVER: &str = "https://static.wixstatic.com/media/b0c0d6_ee71b25cbc554d6596e29122c078d1a4~mv2_d_4302_6072_s_4_2.jpg/v1/fit/w_600,h_900,q_90/cover.jpg";
const STATUS_ONGOING: i32 = 1;

static REPEATER_ITEM: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".wixui-repeater__item").ok());
static BUTTON: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("a.wixui-button").ok());
static CHAPTER_BUTTON: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".wixui-button").ok());
static IMAGE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());
static VIEWER_MODEL: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("script#wix-viewer-model").ok());
static PAGE_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#PAGES_CONTAINER .wixui-image img").ok());
static NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9]+(\.[0-9]+)?").ok());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewerModel {
    site_features_configs: SiteFeaturesConfigs,
}

#[derive(Deserialize)]
struct SiteFeaturesConfigs {
    router: Router,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Router {
    pages_map: HashMap<String, WixPage>,
}

#[derive(Deserialize)]
struct WixPage {
    title: String,
    #[serde(rename = "pageUriSEO")]
    page_uri_seo: String,
}

struct Comic {
    manga: SManga,
    names: Vec<String>,
}

pub struct Cathexis {
    info: SourceInfo,
    net: Net,
}

impl Cathexis {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Cathexis".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Cathexis ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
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

    async fn fetch_comics(&self) -> Result<Vec<Comic>, SourceError> {
        let (document, base) = self.get_document(format!("{BASE_URL}/fan-comics")).await?;
        let titles = page_titles(&document)?;
        let sex_therapy_title = titles
            .get(SEX_THERAPY_PATH.trim_start_matches('/'))
            .ok_or_else(|| SourceError::Other("missing Sex Therapy page".to_owned()))?
            .clone();
        let sex_therapy = SManga {
            url: SEX_THERAPY_PATH.to_owned(),
            title: Some(sex_therapy_title.clone()),
            thumbnail_url: Some(SEX_THERAPY_COVER.to_owned()),
            ..SManga::default()
        };
        let mut comics = vec![Comic {
            manga: sex_therapy,
            names: vec![sex_therapy_title],
        }];
        let item_selector = selector(&REPEATER_ITEM, ".wixui-repeater__item")?;
        let button_selector = selector(&BUTTON, "a.wixui-button")?;
        let image_selector = selector(&IMAGE, "img")?;
        for item in document.select(item_selector) {
            let Some(link) = item
                .select(button_selector)
                .find(|link| link.attr("href").is_some())
            else {
                continue;
            };
            let path = match Url::parse(&abs_url(&base, link, "href")) {
                Ok(url) => url.path().to_owned(),
                Err(_) => continue,
            };
            let Some(title) = titles.get(path.trim_start_matches('/')).cloned() else {
                continue;
            };
            let manga = SManga {
                url: path,
                title: Some(title.clone()),
                thumbnail_url: item
                    .select(image_selector)
                    .next()
                    .map(|image| media_url(&abs_url(&base, image, "src"))),
                update_strategy: UpdateStrategy::OnlyFetchOnce,
                ..SManga::default()
            };
            comics.push(Comic {
                manga,
                names: vec![title, jsoup_text(link)],
            });
        }
        Ok(comics)
    }
}

fn selector(
    selector: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<&'static Selector, SourceError> {
    selector
        .as_ref()
        .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = document.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn origin(base: &Url) -> String {
    let mut out = format!(
        "{}://{}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    );
    if let Some(port) = base.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    out
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    let origin = origin(base);
    if value.starts_with('/') {
        return format!("{origin}{value}");
    }
    let path = base.path();
    let directory = path.rfind('/').map_or("/", |index| &path[..=index]);
    format!("{origin}{directory}{value}")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            decoded.push((high << 4) | low);
            index += 3;
            continue;
        }
        decoded.push(byte);
        index += 1;
    }
    String::from_utf8(decoded).unwrap_or_else(|_| input.to_owned())
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn strip_domain(raw_url: &str) -> String {
    let candidate = raw_url.replace(' ', "%20");
    let candidate = if candidate.starts_with("//") {
        format!("https:{candidate}")
    } else {
        candidate
    };
    Url::parse(&candidate).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn page_titles(document: &Html) -> Result<HashMap<String, String>, SourceError> {
    let model_selector = selector(&VIEWER_MODEL, "script#wix-viewer-model")?;
    let script = document
        .select(model_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing viewer model".to_owned()))?;
    let raw: String = script.text().collect();
    let model: ViewerModel = serde_json::from_str(&raw)
        .map_err(|error| SourceError::Other(format!("invalid viewer model: {error}")))?;
    Ok(model
        .site_features_configs
        .router
        .pages_map
        .into_values()
        .map(|page| (page.page_uri_seo, page.title.trim().to_owned()))
        .collect())
}

fn media_url(source: &str) -> String {
    Url::parse(source)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.nth(1))
                .map(str::to_owned)
        })
        .map_or_else(
            || source.to_owned(),
            |segment| format!("{MEDIA_URL}/{segment}"),
        )
}

fn chapter_number(name: &str) -> Option<f32> {
    NUMBER
        .as_ref()
        .and_then(|regex| regex.find(name))
        .and_then(|found| found.as_str().parse::<f32>().ok())
}

#[async_trait]
impl Source for Cathexis {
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
            mangas: self
                .fetch_comics()
                .await?
                .into_iter()
                .map(|comic| comic.manga)
                .collect(),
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
        let needle = query.trim().to_lowercase();
        let mangas = self
            .fetch_comics()
            .await?
            .into_iter()
            .filter(|comic| {
                comic
                    .names
                    .iter()
                    .any(|name| name.to_lowercase().contains(&needle))
            })
            .map(|comic| comic.manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(Self::manga_url(&manga)).await?;
        let item_selector = selector(&REPEATER_ITEM, ".wixui-repeater__item")?;
        let button_selector = selector(&CHAPTER_BUTTON, ".wixui-button")?;
        let buttons: Vec<ElementRef<'_>> = document
            .select(item_selector)
            .flat_map(|item| item.select(button_selector))
            .collect();
        let links: Vec<ElementRef<'_>> = buttons
            .iter()
            .copied()
            .filter(|link| link.attr("href").is_some())
            .collect();
        let title = page_titles(&document)?
            .get(manga.url.trim_start_matches('/'))
            .cloned()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        manga.title = Some(title);
        manga.author = Some(AUTHOR.to_owned());
        manga.artist = Some(AUTHOR.to_owned());
        if links.is_empty() {
            manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        } else if links.len() < buttons.len() {
            manga.status = STATUS_ONGOING;
        }
        manga.initialized = true;
        let chapters = if links.is_empty() {
            vec![SChapter {
                url: manga.url.clone(),
                name: "Chapter".to_owned(),
                ..SChapter::default()
            }]
        } else {
            let mut chapters: Vec<SChapter> = links
                .iter()
                .map(|link| SChapter {
                    url: strip_domain(&abs_url(&base, *link, "href")),
                    name: jsoup_text(*link),
                    ..SChapter::default()
                })
                .collect();
            chapters.sort_by(|left, right| {
                chapter_number(&right.name)
                    .partial_cmp(&chapter_number(&left.name))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(Self::chapter_url(chapter)).await?;
        let image_selector = selector(&PAGE_IMAGE, "#PAGES_CONTAINER .wixui-image img")?;
        Ok(document
            .select(image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(media_url(&abs_url(&base, image, "src"))),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_titles_trim_and_key_on_the_seo_uri() {
        let document = Html::parse_document(
            r#"<script type="application/json" id="wix-viewer-model">{"siteFeaturesConfigs":{"router":{"pagesMap":{"a":{"title":" Sex Therapy ","pageUriSEO":"sextherapy"},"b":{"title":"Yuuri","pageUriSEO":"yuuri-on-ice"}}}}}</script>"#,
        );
        let titles = page_titles(&document).expect("titles");
        assert_eq!(
            titles.get("sextherapy").map(String::as_str),
            Some("Sex Therapy")
        );
        assert_eq!(
            titles.get("yuuri-on-ice").map(String::as_str),
            Some("Yuuri")
        );
    }

    #[test]
    fn media_urls_keep_only_the_original_media_segment() {
        assert_eq!(
            media_url(
                "https://static.wixstatic.com/media/b0c0d6_a7681f~mv2.jpg/v1/fill/w_237/x.jpg"
            ),
            "https://static.wixstatic.com/media/b0c0d6_a7681f~mv2.jpg"
        );
    }

    #[test]
    fn chapters_sort_by_their_first_number() {
        assert_eq!(chapter_number("Chapter 6"), Some(6.0));
        assert_eq!(chapter_number("Chapter 1.5"), Some(1.5));
        assert_eq!(chapter_number("Coming soon"), None);
    }

    #[test]
    fn strips_the_domain() {
        assert_eq!(
            strip_domain("https://www.cathexis.world/sex-therapy-session-5"),
            "/sex-therapy-session-5"
        );
    }
}
