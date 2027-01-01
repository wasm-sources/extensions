mod html;
mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::America::Los_Angeles;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://novelasmaschafas.blogspot.com";
const SOURCE_ID: i64 = 2_856_728_344_376_003_939;
const MANGA_LIST_PATH: &str = "/p/mangas.html";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static POST_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^/(\d{4}/\d{2})/[^/]+\.html$").ok());
static IMAGE_SIZE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/[swh]\d+[^/]*/([^/]+)$").ok());
static STATUS_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)#(finalizado|en emisi[oó]n|en traducci[oó]n)").ok());
static CHAPTERS_HEADING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\s*\**cap[ií]tulos:?\**\s*$").ok());

pub struct NovelasChafas {
    info: SourceInfo,
    net: Net,
}

impl NovelasChafas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Novelas Chafas".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Novelas Chafas ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_manga_list(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_doc(&page_url(MANGA_LIST_PATH)).await?;
        let cards = parse_selector(".post-body a.tarjeta-novel")?;
        let titles = parse_selector(".titulo-novel")?;
        let images = parse_selector("img")?;
        let mut mangas: Vec<SManga> = Vec::new();
        for card in doc.select(&cards) {
            let href = abs_url(&base, card, "href");
            let Ok(parsed) = Url::parse(&href) else {
                continue;
            };
            let url = parsed.path().to_owned();
            if mangas.iter().any(|manga| manga.url == url) {
                continue;
            }
            let Some(title) = card.select(&titles).next() else {
                continue;
            };
            mangas.push(SManga {
                url,
                title: Some(jsoup_text(title)),
                thumbnail_url: card
                    .select(&images)
                    .next()
                    .map(|image| original_size(&abs_url(&base, image, "src"))),
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(mangas)
    }
}

fn page_url(path: &str) -> String {
    format!("{BASE_URL}{path}?m=1")
}

fn original_size(url: &str) -> String {
    IMAGE_SIZE.as_ref().map_or_else(
        || url.to_owned(),
        |regex| regex.replace_all(url, "/s0/$1").into_owned(),
    )
}

fn without_accents(text: &str) -> String {
    text.nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .collect::<String>()
}

fn chapter_path(href: &str, base: &Url) -> Option<(String, String)> {
    let parsed = Url::parse(href).ok()?;
    if parsed.host_str() != base.host_str() {
        return None;
    }
    let path = parsed.path().to_owned();
    let month = POST_PATH
        .as_ref()?
        .captures(&path)?
        .get(1)?
        .as_str()
        .to_owned();
    Some((path, month))
}

fn month_timestamp(month: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(&format!("{month}/01"), "%Y/%m/%d") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Los_Angeles
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn status_from(text: &str) -> i32 {
    let Some(regex) = STATUS_REGEX.as_ref() else {
        return STATUS_UNKNOWN;
    };
    match regex
        .captures(text)
        .and_then(|captures| captures.get(1))
        .map(|group| group.as_str().to_lowercase())
    {
        None => STATUS_UNKNOWN,
        Some(word) if word == "finalizado" => STATUS_COMPLETED,
        Some(_) => STATUS_ONGOING,
    }
}

fn synopsis(body: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let mut fragment = Html::parse_fragment(&body.inner_html());
    let body_id = fragment.root_element().id();
    let removable = parse_selector("script, style, summary")?;
    let removable_ids: Vec<_> = fragment
        .select(&removable)
        .map(|element| element.id())
        .collect();
    for id in removable_ids {
        if let Some(mut node) = fragment.tree.get_mut(id) {
            node.detach();
        }
    }
    let links = parse_selector("a[href]")?;
    let chapter_link = fragment
        .select(&links)
        .find(|link| chapter_path(&abs_url(base, *link, "href"), base).is_some())
        .map(|link| link.id());
    if let Some(link_id) = chapter_link {
        let mut current = link_id;
        loop {
            loop {
                let sibling = fragment
                    .tree
                    .get(current)
                    .and_then(|node| node.next_sibling())
                    .map(|sibling| sibling.id());
                let Some(sibling) = sibling else {
                    break;
                };
                if let Some(mut node) = fragment.tree.get_mut(sibling) {
                    node.detach();
                }
            }
            let parent = fragment
                .tree
                .get(current)
                .and_then(|node| node.parent())
                .map(|parent| parent.id());
            let Some(parent) = parent else {
                break;
            };
            if parent == body_id {
                break;
            }
            current = parent;
        }
        if let Some(mut link) = fragment.tree.get_mut(link_id) {
            link.detach();
        }
    }
    let markdown = element_to_markdown(fragment.root_element(), base);
    let cleaned = CHAPTERS_HEADING.as_ref().map_or_else(
        || markdown.clone(),
        |regex| regex.replace_all(&markdown, "").into_owned(),
    );
    let cleaned = cleaned.trim().to_owned();
    Ok((!cleaned.is_empty()).then_some(cleaned))
}

fn parse_details(doc: &Html, manga: &SManga, base: &Url) -> Result<SManga, SourceError> {
    let body_selector = parse_selector(".post-body")?;
    let title_selector = parse_selector(".post-title")?;
    let image_selector = parse_selector("img")?;
    let body = doc
        .select(&body_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing post body".to_owned()))?;
    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
    let status = status_from(&jsoup_text(body));
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url: body
            .select(&image_selector)
            .next()
            .map(|image| original_size(&abs_url(base, image, "src"))),
        description: synopsis(body, base)?,
        status,
        update_strategy: if status == STATUS_COMPLETED {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        },
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let body_selector = parse_selector(".post-body")?;
    let links = parse_selector("a[href]")?;
    let body = doc
        .select(&body_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing post body".to_owned()))?;
    let mut chapters: Vec<SChapter> = Vec::new();
    for link in body.select(&links) {
        let href = abs_url(base, link, "href");
        let Some((path, month)) = chapter_path(&href, base) else {
            continue;
        };
        let text = jsoup_text(link);
        if text.is_empty() {
            continue;
        }
        if chapters.iter().any(|chapter| chapter.url == path) {
            continue;
        }
        let name = if text.parse::<f64>().is_ok() {
            format!("Capítulo {text}")
        } else {
            text
        };
        chapters.push(SChapter {
            url: path,
            name,
            date_upload: month_timestamp(&month),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

#[derive(Deserialize)]
struct FeedResponseDto {
    feed: FeedDto,
}

#[derive(Deserialize)]
struct FeedDto {
    entry: Vec<EntryDto>,
}

#[derive(Deserialize)]
struct EntryDto {
    content: TextDto,
}

#[derive(Deserialize)]
struct TextDto {
    #[serde(rename = "$t")]
    t: String,
}

fn is_other_site(image: ElementRef<'_>, base: &Url) -> bool {
    let Some(link) = image
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|element| element.value().name() == "a" && element.attr("href").is_some())
    else {
        return false;
    };
    let Some(link) = Url::parse(&abs_url(base, link, "href")).ok() else {
        return false;
    };
    let src_host = Url::parse(&abs_url(base, image, "src"))
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    link.host_str().map(str::to_owned) != src_host
}

fn parse_pages(content: &str, base: &Url) -> Result<Vec<Page>, SourceError> {
    let fragment = Html::parse_fragment(content);
    let images = parse_selector("img")?;
    Ok(fragment
        .select(&images)
        .filter(|image| !is_other_site(*image, base))
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(original_size(&abs_url(base, image, "src"))),
            music_key: None,
        })
        .collect())
}

#[async_trait]
impl Source for NovelasChafas {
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
            mangas: self.get_manga_list().await?,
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
        let needle = without_accents(query.trim()).to_lowercase();
        let mangas =
            self.get_manga_list()
                .await?
                .into_iter()
                .filter(|manga| {
                    manga.title.as_deref().is_some_and(|title| {
                        without_accents(title).to_lowercase().contains(&needle)
                    })
                })
                .collect();
        Ok(MangasPage {
            mangas,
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
        let (doc, base) = self.get_doc(&page_url(&manga.url)).await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &manga, &base)?,
            chapters: parse_chapters(&doc, &base)?,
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
        let url = format!(
            "{BASE_URL}/feeds/posts/default?alt=json&path={}",
            encode_query_component(&chapter.url)
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let feed: FeedResponseDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse feed: {error}")))?;
        let entry = feed
            .feed
            .entry
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("empty feed".to_owned()))?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        parse_pages(&entry.content.t, &base)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

fn encode_query_component(input: &str) -> String {
    use std::fmt::Write as _;
    input.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blogger_sizes_become_the_original() {
        assert_eq!(
            original_size("https://x/img/s1600/a%20b.jpg"),
            "https://x/img/s0/a%20b.jpg"
        );
        assert_eq!(
            original_size("https://x/img/w320-h200/cover.png"),
            "https://x/img/s0/cover.png"
        );
        assert_eq!(
            original_size("https://x/img/plain.jpg"),
            "https://x/img/plain.jpg"
        );
    }

    #[test]
    fn accents_are_dropped_for_search() {
        assert_eq!(without_accents("Érase una vez"), "Erase una vez");
        assert_eq!(without_accents("Cuándo"), "Cuando");
    }

    #[test]
    fn chapter_paths_need_the_post_pattern_and_site_host() {
        let base = Url::parse(BASE_URL).unwrap();
        assert_eq!(
            chapter_path(
                "https://novelasmaschafas.blogspot.com/2025/05/5_24.html?m=1",
                &base
            ),
            Some(("/2025/05/5_24.html".to_owned(), "2025/05".to_owned()))
        );
        assert_eq!(
            chapter_path("https://novelasmaschafas.blogspot.com/p/mangas.html", &base),
            None
        );
        assert_eq!(
            chapter_path("https://example.com/2025/05/5_24.html", &base),
            None
        );
    }

    #[test]
    fn months_are_read_at_los_angeles_midnight() {
        assert_eq!(month_timestamp("2025/05"), 1_746_082_800_000);
        assert_eq!(month_timestamp("2025/02"), 1_738_396_800_000);
        assert_eq!(month_timestamp("nope"), 0);
    }

    #[test]
    fn statuses_map_like_the_source() {
        assert_eq!(status_from("#FINALIZADO texto"), STATUS_COMPLETED);
        assert_eq!(status_from("#En emisión texto"), STATUS_ONGOING);
        assert_eq!(status_from("#En traducción"), STATUS_ONGOING);
        assert_eq!(status_from("sin estado"), STATUS_UNKNOWN);
    }

    #[test]
    fn feed_paths_are_query_encoded() {
        assert_eq!(
            encode_query_component("/2025/05/5_24.html"),
            "%2F2025%2F05%2F5_24.html"
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
