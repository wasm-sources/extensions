#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic.bh3.com";
const SOURCE_ID: i64 = 5_943_234_929_466_346_733;
const TITLE: &str = "《崩坏3》IP站";
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

static BOOK_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(r#"a[href*="book"]"#).ok());
static CONTAINER: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.container").ok());
static CONTAINER_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.container-title").ok());
static COVER: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img.cover").ok());
static DETAIL_INFO: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.detail_info1").ok());
static DETAIL_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.title").ok());
static PAGE_IMAGES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("img.lazy.comic_img").ok());
static IMAGE: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());

#[derive(Deserialize)]
struct Dto {
    title: String,
    #[serde(rename = "bookid")]
    book_id: Number,
    #[serde(rename = "chapterid")]
    chapter_id: Number,
    timestamp: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Number {
    Integer(i32),
    Text(String),
}

impl Number {
    fn value(&self) -> Result<i32, SourceError> {
        match self {
            Self::Integer(value) => Ok(*value),
            Self::Text(text) => text
                .trim()
                .parse::<i32>()
                .map_err(|error| SourceError::Other(format!("invalid chapter number: {error}"))),
        }
    }
}

pub struct BH3 {
    info: SourceInfo,
    net: Net,
}

impl BH3 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: TITLE.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{TITLE} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let body = self
            .net
            .send(Request::get(format!("{BASE_URL}{}/get_chapter", manga.url)))
            .await?
            .success()?
            .body;
        let chapters: Vec<Dto> = serde_json::from_slice(&body)
            .map_err(|error| SourceError::Other(format!("invalid chapter list: {error}")))?;
        chapters
            .into_iter()
            .map(|dto| {
                let book_id = dto.book_id.value()?;
                let chapter_id = dto.chapter_id.value()?;
                Ok(SChapter {
                    url: format!("/book/{book_id}/{chapter_id}"),
                    name: dto.title,
                    chapter_number: num_to_f32(chapter_id),
                    scanlator: None,
                    date_upload: parse_date(&dto.timestamp),
                    memo: serde_json::Map::new(),
                    ..Default::default()
                })
            })
            .collect()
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn parse_date(value: &str) -> i64 {
    let Ok(date) = NaiveDateTime::parse_from_str(value.trim(), DATE_FORMAT) else {
        return 0;
    };
    Local
        .from_local_datetime(&date)
        .single()
        .map_or(0, |local| local.timestamp_millis())
}

fn num_to_f32(value: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32"
    )]
    let number = value as f32;
    number
}

#[async_trait]
impl Source for BH3 {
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
        let (doc, base) = self.get_document(format!("{BASE_URL}/book")).await?;
        let links = selector(&BOOK_LINKS, r#"a[href*="book"]"#)?;
        let container = selector(&CONTAINER, "div.container")?;
        let container_title = selector(&CONTAINER_TITLE, "div.container-title")?;
        let image = selector(&IMAGE, "img")?;
        let mangas = doc
            .select(links)
            .map(|link| SManga {
                url: format!(
                    "/book/{}",
                    link.select(container)
                        .next()
                        .and_then(|container| container.attr("id"))
                        .unwrap_or_default()
                ),
                title: Some(
                    link.select(container_title)
                        .next()
                        .map_or_else(String::new, jsoup_text),
                ),
                thumbnail_url: link
                    .select(image)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other("No search".to_owned()))
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if fetch_details {
            let (doc, base) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            manga.thumbnail_url = doc
                .select(selector(&COVER, "img.cover")?)
                .next()
                .map(|cover| abs_url(&base, cover, "src"));
            manga.description = doc
                .select(selector(&DETAIL_INFO, "div.detail_info1")?)
                .next()
                .map(jsoup_text);
            manga.title = Some(
                doc.select(selector(&DETAIL_TITLE, "div.title")?)
                    .next()
                    .map_or_else(String::new, jsoup_text),
            );
        }
        manga.initialized = true;
        let chapters = if fetch_chapters {
            self.chapters(&manga).await?
        } else {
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let images = selector(&PAGE_IMAGES, "img.lazy.comic_img")?;
        Ok(doc
            .select(images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.attr("data-original").unwrap_or_default().to_owned()),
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
    fn dates_are_local_times_in_the_system_zone() {
        let expected = Local
            .with_ymd_and_hms(2016, 10, 27, 0, 0, 0)
            .single()
            .expect("local date")
            .timestamp_millis();
        assert_eq!(parse_date("2016-10-27 00:00:00"), expected);
        assert_eq!(parse_date("2016-10-27"), 0);
    }

    #[test]
    fn chapter_numbers_accept_strings_and_integers() {
        assert_eq!(Number::Text("7".to_owned()).value().ok(), Some(7));
        assert_eq!(Number::Integer(1001).value().ok(), Some(1001));
        assert!(Number::Text("x".to_owned()).value().is_err());
    }

    #[test]
    fn chapter_dtos_keep_the_documented_fields() {
        let body = br#"[{"id":"47","title":"Chapter","bookid":"1001","chapterid":"7","timestamp":"2016-10-27 00:00:00"}]"#;
        let chapters: Vec<Dto> = serde_json::from_slice(body).expect("chapters");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().title, "Chapter");
        assert_eq!(chapters.first().unwrap().book_id.value().ok(), Some(1001));
        assert_eq!(chapters.first().unwrap().chapter_id.value().ok(), Some(7));
    }
}
