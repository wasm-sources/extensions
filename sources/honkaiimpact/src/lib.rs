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

const BASE_URL: &str = "https://manga.honkaiimpact3.com";
const SOURCE_ID: i64 = 5_652_636_928_388_608_981;
const DATE_PATTERN: &str = "%Y-%m-%d %H:%M:%S";

static BOOK_LINKS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("a[href*=book]").ok());
static CARD_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".container-title").ok());
static CARD_COVER: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".container-cover img").ok());
static DETAIL_COVER: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("img.cover").ok());
static DETAIL_INFO: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.detail_info1").ok());
static DETAIL_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("div.title").ok());
static PAGE_IMAGES: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("img.lazy.comic_img").ok());

#[derive(Deserialize)]
#[serde(untagged)]
enum JsonNumber {
    Number(f64),
    Text(String),
}

impl JsonNumber {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            Self::Text(text) => text.parse::<f64>().ok(),
        }
    }
}

#[derive(Deserialize)]
struct ChapterDto {
    title: String,
    bookid: JsonNumber,
    chapterid: JsonNumber,
    timestamp: String,
}

impl ChapterDto {
    fn to_schapter(&self) -> Result<SChapter, SourceError> {
        let book_id = self
            .bookid
            .as_f64()
            .ok_or_else(|| SourceError::Other(format!("bad book id in {}", self.title)))?
            .trunc();
        let chapter_id = self
            .chapterid
            .as_f64()
            .ok_or_else(|| SourceError::Other(format!("bad chapter id in {}", self.title)))?;
        let chapter_number = {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32 (ADR-010), like the original Float"
            )]
            let value = chapter_id as f32;
            value
        };
        Ok(SChapter {
            name: self.title.clone(),
            url: format!("/book/{book_id}/{}", chapter_id.trunc()),
            date_upload: parse_date(&self.timestamp),
            chapter_number,
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
    }
}

pub struct Honkaiimpact {
    info: SourceInfo,
    net: Net,
}

impl Honkaiimpact {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Honkai Impact 3rd".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Honkai Impact 3rd ({})", lang.to_uppercase()),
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

    async fn book_list(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_document(format!("{BASE_URL}/book")).await?;
        let link_sel = selector(&BOOK_LINKS, "a[href*=book]")?;
        Ok(doc
            .select(link_sel)
            .map(|link| card_to_manga(link, &base))
            .collect())
    }

    async fn fetch_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(SManga {
            thumbnail_url: doc
                .select(selector(&DETAIL_COVER, "img.cover")?)
                .next()
                .map(|element| abs_url(&base, element, "src")),
            description: doc
                .select(selector(&DETAIL_INFO, "div.detail_info1")?)
                .next()
                .map(jsoup_text),
            title: doc
                .select(selector(&DETAIL_TITLE, "div.title")?)
                .next()
                .map(jsoup_text),
            initialized: true,
            ..SManga::default()
        })
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}/get_chapter", manga.url)))
            .await?
            .success()?;
        let chapters: Vec<ChapterDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        chapters.iter().map(ChapterDto::to_schapter).collect()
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

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn card_to_manga(link: ElementRef<'_>, base: &Url) -> SManga {
    let title = CARD_TITLE
        .as_ref()
        .and_then(|sel| link.select(sel).next())
        .map(jsoup_text);
    let thumbnail_url = CARD_COVER
        .as_ref()
        .and_then(|sel| link.select(sel).next())
        .map(|element| abs_url(base, element, "src"));
    SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title,
        thumbnail_url,
        ..SManga::default()
    }
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDateTime::parse_from_str(raw, DATE_PATTERN) else {
        return 0;
    };
    Local
        .from_local_datetime(&date)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

#[async_trait]
impl Source for Honkaiimpact {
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
            mangas: self.book_list().await?,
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
            .book_list()
            .await?
            .into_iter()
            .filter(|manga| {
                query.is_empty()
                    || manga
                        .title
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&needle)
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
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated_manga = if fetch_details {
            self.fetch_manga_details(&manga).await?
        } else {
            manga.clone()
        };
        updated_manga.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&manga).await?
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
        let image_sel = selector(&PAGE_IMAGES, "img.lazy.comic_img")?;
        Ok(doc
            .select(image_sel)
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

    fn dto(book: &str, chapter: &str) -> ChapterDto {
        ChapterDto {
            title: format!("Chapter {chapter}"),
            bookid: JsonNumber::Text(book.to_owned()),
            chapterid: JsonNumber::Text(chapter.to_owned()),
            timestamp: "2020-01-07 15:30:07".to_owned(),
        }
    }

    #[test]
    fn chapters_accept_quoted_numbers() {
        let chapter = dto("1011", "14").to_schapter().expect("chapter");
        assert_eq!(chapter.url, "/book/1011/14");
        assert_eq!(chapter.name, "Chapter 14");
        assert_eq!(chapter.chapter_number, 14.0);
        assert_eq!(chapter.date_upload, 1_578_385_807_000);
    }

    #[test]
    fn chapters_also_accept_real_numbers() {
        let chapter = ChapterDto {
            title: "x".to_owned(),
            bookid: JsonNumber::Number(1005.0),
            chapterid: JsonNumber::Number(3.5),
            timestamp: "2020-01-07 15:30:07".to_owned(),
        }
        .to_schapter()
        .expect("chapter");
        assert_eq!(chapter.url, "/book/1005/3");
        assert_eq!(chapter.chapter_number, 3.5);
    }

    #[test]
    fn bad_ids_and_dates_fail_or_fall_back() {
        assert!(
            ChapterDto {
                title: "x".to_owned(),
                bookid: JsonNumber::Text("nope".to_owned()),
                chapterid: JsonNumber::Number(1.0),
                timestamp: String::new(),
            }
            .to_schapter()
            .is_err()
        );
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn book_links_keep_the_path_and_read_both_parts() {
        let doc = Html::parse_document(
            r#"<a href="https://manga.honkaiimpact3.com/book/1011">
                 <div class="container"><div class="container-cover"><img src="https://x.test/1011.jpg"></div>
                 <div class="container-title">Elan Palatinus <div class="container-title-button"></div></div></div>
               </a>"#,
        );
        let base = Url::parse("https://manga.honkaiimpact3.com/book").expect("url");
        let link = doc
            .select(BOOK_LINKS.as_ref().expect("selector"))
            .next()
            .expect("link");
        let manga = card_to_manga(link, &base);
        assert_eq!(manga.url, "/book/1011");
        assert_eq!(manga.title.as_deref(), Some("Elan Palatinus"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://x.test/1011.jpg")
        );
        assert_eq!(strip_domain("https://x.test/a/b?c=1"), "/a/b?c=1");
    }
}
