mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 598_707_873_076_825_459;
const BASE_URL: &str = "https://boli-blog.pl";
const IMAGE_EXTENSIONS: &[&str] = &[".jpg", ".jpeg", ".png", ".gif", ".bmp", ".webp"];

pub struct BoliBlog {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl BoliBlog {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Boli Blog".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Boli Blog ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_chapters_page(&self, page: u32) -> Result<Vec<SChapter>, SourceError> {
        let url = format!("{BASE_URL}/page/{page}/");
        let response = self.net.send(Request::get(url)).await?;
        if response.code == 404 {
            return Ok(Vec::new());
        }
        let response = response.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        let article_selector = parse_selector("article")?;
        let img_selector = parse_selector("img")?;
        let title_selector = parse_selector(".entry-title a")?;
        let time_selector = parse_selector("time")?;

        let mut chapters = Vec::new();
        for article in document.select(&article_selector) {
            if article.select(&img_selector).next().is_none() {
                continue;
            }
            let title = article
                .select(&title_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing entry title".to_owned()))?;
            let href = abs_url(&base, title, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?;
            let date_upload = article
                .select(&time_selector)
                .next()
                .and_then(|element| element.attr("datetime"))
                .and_then(parse_iso_instant)
                .unwrap_or(0);
            chapters.push(SChapter {
                url: parsed.path().to_owned(),
                name: jsoup_text(title),
                chapter_number: -1.0,
                scanlator: None,
                date_upload,
                memo: Map::new(),
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }
}

fn manga_entry() -> SManga {
    SManga {
        url: String::new(),
        title: Some("Boli Blog - Blog o cycuszkach".to_owned()),
        thumbnail_url: Some(
            "https://2.bp.blogspot.com/-3CAtxKVS5SQ/U-luSVUbLkI/AAAAAAAAA0s/QQUn74smth0/s1600/apples.png"
                .to_owned(),
        ),
        artist: None,
        author: Some("AU".to_owned()),
        description: Some("Blog o cycuszkach".to_owned()),
        genre: None,
        status: 1,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    }
}

fn parse_iso_instant(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn usize_to_f64(value: usize) -> f64 {
    u32::try_from(value).map_or(f64::NAN, f64::from)
}

fn usize_to_f32(value: usize) -> f32 {
    u16::try_from(value).map_or_else(
        |_| usize_to_f64(value).to_string().parse().unwrap_or(-1.0),
        f32::from,
    )
}

#[async_trait]
impl Source for BoliBlog {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![manga_entry()],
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
        let entry = manga_entry();
        let matches = entry
            .title
            .as_deref()
            .is_some_and(|title| title.to_lowercase().contains(&query.to_lowercase()));
        let mangas = if matches { vec![entry] } else { Vec::new() };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }

        let latest_chapter_url = chapters.first().map(|chapter| chapter.url.clone());
        let mut new_chapters = Vec::new();
        let mut page = 1_u32;

        loop {
            let page_chapters = self.get_chapters_page(page).await?;
            if page_chapters.is_empty() {
                break;
            }
            let total_in_page = page_chapters.len();
            let new_page_chapters: Vec<SChapter> = page_chapters
                .into_iter()
                .take_while(|chapter| latest_chapter_url.as_deref() != Some(chapter.url.as_str()))
                .collect();
            let taken = new_page_chapters.len();
            new_chapters.extend(new_page_chapters);
            if taken < total_in_page {
                break;
            }
            page = page.saturating_add(1);
        }

        let total = chapters.len().saturating_add(new_chapters.len());
        for (index, chapter) in new_chapters.iter_mut().enumerate() {
            let number = total.saturating_sub(index);
            chapter.chapter_number = usize_to_f32(number);
            chapter.number = Some(chapter_number_string(usize_to_f64(number)));
        }

        let mut seen = HashSet::new();
        let merged = new_chapters
            .into_iter()
            .chain(chapters)
            .filter(|chapter| seen.insert(chapter.url.clone()))
            .collect();

        Ok(MangaUpdate {
            manga,
            chapters: merged,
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
        let url = format!("{BASE_URL}{}", chapter.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        let img_selector = parse_selector("div.entry-content img")?;

        let mut pages = Vec::new();
        let mut page_number = 1_i32;

        for img in document.select(&img_selector) {
            let src = abs_url(&base, img, "src");
            if !src.contains("imageshack.us") {
                pages.push(Page {
                    index: page_number,
                    url: String::new(),
                    image_url: Some(src),
                    music_key: None,
                });
                page_number = page_number.saturating_add(1);
            }

            let parent_link = img
                .ancestors()
                .filter_map(ElementRef::wrap)
                .find(|element| element.value().name().eq_ignore_ascii_case("a"));
            if let Some(link) = parent_link {
                let href = abs_url(&base, link, "href");
                let lower = href.to_ascii_lowercase();
                if !href.is_empty()
                    && IMAGE_EXTENSIONS.iter().any(|ext| lower.contains(ext))
                    && !href.contains("imageshack.us")
                {
                    pages.push(Page {
                        index: page_number,
                        url: String::new(),
                        image_url: Some(href),
                        music_key: None,
                    });
                    page_number = page_number.saturating_add(1);
                }
            }
        }

        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
}
