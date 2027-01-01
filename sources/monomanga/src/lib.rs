mod dto;
mod filters;
mod flight;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterDto, ChapterListResponseDto, ChapterPageDto, MangaPageDto};
use crate::filters::{GENRES, SORTS, STATUSES, TYPES};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://monomanga.com.tr";
const CDN_URL: &str = "https://cdn.monomanga.com.tr";
const SOURCE_ID: i64 = 7_385_940_383_162_035_314;
const PAGE_LIMIT: i64 = 100;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_DROPPED: i32 = 7;
const STATUS_ON_HIATUS: i32 = 6;

pub struct MonoManga {
    info: SourceInfo,
    net: Net,
}

impl MonoManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mono Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Mono Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_request(&self, request: Request) -> Result<Response, SourceError> {
        self.net.send(request).await
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.get_request(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_rsc(&self, url: &str) -> Result<String, SourceError> {
        let response = self
            .get_request(Request::get(url).header("RSC", "1"))
            .await?
            .success()?;
        Ok(response.text())
    }

    async fn manga_page(&self, manga_url: &str) -> Result<MangaPageDto, SourceError> {
        let body = self.get_rsc(&format!("{BASE_URL}{manga_url}")).await?;
        let found = flight::from_rsc(&body)
            .find(&|value| value.get("manga").is_some() && value.get("initialChapters").is_some())
            .ok_or_else(|| {
                SourceError::Other(
                    "Manga detayları ayıklanamadı (Failed to extract manga details)".to_owned(),
                )
            })?;
        serde_json::from_value(found)
            .map_err(|error| SourceError::Other(format!("invalid manga payload: {error}")))
    }

    async fn parse_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&url).await?;
        let card_sel = selector("article.manga-card")?;
        let anchor_sel = selector("a")?;
        let title_sel = selector("h3")?;
        let img_sel = selector("img")?;
        let span_sel = selector("span")?;
        let mut mangas = Vec::new();
        for element in doc.select(&card_sel) {
            let is_novel = element
                .select(&span_sel)
                .any(|span| jsoup_text(span).to_lowercase() == "novel");
            if is_novel {
                continue;
            }
            let Some(anchor) = element.select(&anchor_sel).next() else {
                continue;
            };
            let anchor_title = || anchor.attr("title").map_or_else(String::new, str::to_owned);
            let title = element
                .select(&title_sel)
                .next()
                .map_or_else(anchor_title, jsoup_text);
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, anchor, "href")),
                title: Some(title),
                thumbnail_url: element
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        let next_sel =
            selector("nav[aria-label='Sayfalama'] a[aria-label='Sonraki sayfa']:not([disabled])")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn chapter_list(&self, dto: &MangaPageDto) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters: Vec<SChapter> = dto
            .initial_chapters
            .iter()
            .map(|chapter| to_chapter(chapter, &dto.manga.slug))
            .collect();
        if !dto.initial_has_more {
            return Ok(chapters);
        }
        let mut fetched: Vec<String> = chapters.iter().map(|chapter| chapter.url.clone()).collect();
        match dto.manga.volumes.as_deref() {
            Some(volumes) if !volumes.is_empty() => {
                for volume in volumes.iter().rev() {
                    let min = volume.start_chapter.to_string();
                    let min = min.strip_suffix(".0").unwrap_or(&min);
                    let max = volume.end_chapter.to_string();
                    let max = max.strip_suffix(".0").unwrap_or(&max);
                    let url = format!(
                        "{BASE_URL}/api/manga/{}/chapters?sort=desc&minChapter={min}&maxChapter={max}",
                        dto.manga.id
                    );
                    let page: ChapterListResponseDto = self.get_json(&url).await?;
                    for chapter in page.data {
                        push_unique(&mut chapters, &mut fetched, &chapter, &dto.manga.slug);
                    }
                }
            }
            _ => {
                let mut offset = i64::try_from(chapters.len()).unwrap_or(0);
                loop {
                    let url = format!(
                        "{BASE_URL}/api/manga/{}/chapters?sort=desc&limit={PAGE_LIMIT}&offset={offset}",
                        dto.manga.id
                    );
                    let page: ChapterListResponseDto = self.get_json(&url).await?;
                    for chapter in &page.data {
                        push_unique(&mut chapters, &mut fetched, chapter, &dto.manga.slug);
                    }
                    if !page.has_more {
                        break;
                    }
                    offset = page.next_offset.unwrap_or_else(|| {
                        offset.saturating_add(i64::try_from(page.data.len()).unwrap_or(0))
                    });
                }
            }
        }
        Ok(chapters)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.get_request(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .get_request(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn push_unique(
    chapters: &mut Vec<SChapter>,
    fetched: &mut Vec<String>,
    chapter: &ChapterDto,
    manga_slug: &str,
) {
    let mapped = to_chapter(chapter, manga_slug);
    if fetched.contains(&mapped.url) {
        return;
    }
    fetched.push(mapped.url.clone());
    chapters.push(mapped);
}

fn to_chapter(chapter: &ChapterDto, manga_slug: &str) -> SChapter {
    SChapter {
        url: format!("/manga/{manga_slug}/{}", chapter.slug),
        name: chapter.chapter_name(),
        number: chapter.chapter_number.map(|n| n.to_string()),
        chapter_number: chapter.chapter_number(),
        date_upload: chapter.date_upload(),
        ..SChapter::default()
    }
}

fn details(dto: &MangaPageDto) -> SManga {
    let manga = &dto.manga;
    let mut tags: Vec<String> = manga.genres.as_deref().map_or_else(Vec::new, |genres| {
        genres.iter().map(|genre| genre.name.clone()).collect()
    });
    if let Some(kind) = manga.kind.as_deref() {
        tags.push(capitalize(kind));
    }
    let status = match manga.status.as_deref().map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("dropped") => STATUS_DROPPED,
        _ => STATUS_UNKNOWN,
    };
    SManga {
        title: Some(manga.name.clone()),
        author: manga.author.clone(),
        artist: manga.artist.clone(),
        original_language: manga
            .kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        description: manga.summary.clone(),
        genre: Some(tags.join(", ")),
        genres: tags,
        status,
        thumbnail_url: manga.cover_image.as_deref().map(|cover| {
            if cover.starts_with("http") {
                cover.to_owned()
            } else {
                format!("{CDN_URL}/{cover}")
            }
        }),
        initialized: true,
        ..SManga::default()
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[async_trait]
impl Source for MonoManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_list(format!("{BASE_URL}/manga?page={page}&sort=most_chapters"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_list(format!("{BASE_URL}/manga?page={page}&sort=newest"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/manga"))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let sort = filters::selected(SORTS, filters, 3);
        {
            let mut query_pairs = url.query_pairs_mut();
            query_pairs.append_pair("page", &page.to_string());
            if !query.is_empty() {
                query_pairs.append_pair("search", query);
            }
            for (parameter, pairs, position) in [
                ("genre", GENRES, 0),
                ("status", STATUSES, 1),
                ("type", TYPES, 2),
            ] {
                let value = filters::selected(pairs, filters, position);
                if value != "all" {
                    query_pairs.append_pair(parameter, &value);
                }
            }
            query_pairs.append_pair("sort", &sort);
        }
        self.parse_list(url.into()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let dto = self.manga_page(&manga.url).await?;
        let updated_chapters = if fetch_chapters {
            self.chapter_list(&dto).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details(&dto),
            chapters: updated_chapters,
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
        let body = self.get_rsc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let found = flight::from_rsc(&body)
            .find(&|value| {
                value
                    .get("chapter")
                    .and_then(|chapter| chapter.as_object())
                    .is_some_and(|chapter| chapter.contains_key("content"))
            })
            .ok_or_else(|| {
                SourceError::Other(
                    "Sayfa listesi ayıklanamadı (Failed to extract page list)".to_owned(),
                )
            })?;
        let dto: ChapterPageDto = serde_json::from_value(found)
            .map_err(|error| SourceError::Other(format!("invalid chapter payload: {error}")))?;
        Ok(dto
            .chapter
            .content
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if image.starts_with("http") {
                    image
                } else {
                    format!("{CDN_URL}/{image}")
                }),
                music_key: None,
            })
            .collect())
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, rest)) = value.split_once("://")
        && matches!(scheme, "http" | "https")
        && !rest.is_empty()
    {
        return value.to_owned();
    }
    if value.starts_with('/') {
        return format!("{}{value}", base.origin().ascii_serialization());
    }
    base.join(value).map_or_default(Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    if let Some((scheme, rest)) = raw_url.split_once("://")
        && matches!(scheme, "http" | "https")
    {
        return rest
            .find('/')
            .map_or_else(String::new, |index| rest[index..].to_owned());
    }
    raw_url.to_owned()
}
