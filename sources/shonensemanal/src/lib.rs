mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangas.shonensemanal.cc";
const HOME_URL: &str = "https://mangas.shonensemanal.cc/";
const SITE_HOST: &str = "mangas.shonensemanal.cc";
const SOURCE_ID: i64 = 5_653_520_993_306_857_191;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
const GENRE_VALUES: [&str; 3] = ["Todos", "Shonen", "Seinen"];
const MISSING_MANGA: &str = "El manga ya no está en el sitio";
const EXTERNAL_CHAPTER: &str =
    "Este capítulo se publica en otro sitio. Ábrelo en el WebView para leerlo.";

static CATALOG_MARKER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"mangaDataJson\s*=\s*""#).ok());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderChapterDto {
    #[serde(default)]
    osts: Vec<OstDto>,
    #[serde(default)]
    ost_transitions: Vec<OstTransitionDto>,
}

#[derive(Deserialize)]
struct OstDto {
    id: i32,
    src: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OstTransitionDto {
    page: i32,
    progress: f64,
    page_end: Option<i32>,
    progress_end: Option<f64>,
    to: i32,
}

impl ReaderChapterDto {
    fn track_per_page(&self, page_count: usize) -> Vec<Option<String>> {
        let sources: HashMap<i32, &str> = self
            .osts
            .iter()
            .map(|ost| (ost.id, ost.src.as_str()))
            .collect();
        (1..=page_count)
            .map(|page| {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "chapter page counts fit exactly in f64"
                )]
                let pos = page as f64;
                self.ost_transitions
                    .iter()
                    .find(|tr| {
                        let start = f64::from(tr.page) + tr.progress;
                        let within_end = tr.page_end.is_none_or(|end| {
                            pos < f64::from(end) + tr.progress_end.unwrap_or(0.0)
                        });
                        pos >= start && within_end
                    })
                    .and_then(|tr| sources.get(&tr.to).copied())
                    .map(str::to_owned)
            })
            .collect()
    }
}

#[derive(Clone, Deserialize)]
struct MangaDto {
    slug: String,
    name: String,
    description: Option<String>,
    year: String,
    author: String,
    card_image: String,
    genre_name: String,
    tags: Vec<String>,
}

impl MangaDto {
    fn into_manga(self) -> SManga {
        let genre = std::iter::once(self.genre_name)
            .chain(self.tags)
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let mut md = MarkdownDescription::default();
        md.info(&self.year);
        md.description(self.description.as_deref());
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.name),
            thumbnail_url: Some(self.card_image),
            author: (!self.author.is_empty()).then_some(self.author),
            genre: (!genre.is_empty()).then_some(genre),
            description: md.build(),
            initialized: true,
            ..SManga::default()
        }
    }
}

pub struct ShonenSemanal {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn extract_catalog(document: &Html) -> Result<Vec<MangaDto>, SourceError> {
    let script_sel = selector("script")?;
    let script = document
        .select(&script_sel)
        .map(|el| el.text().collect::<String>())
        .find(|text| text.contains("mangaDataJson"))
        .ok_or_else(|| SourceError::Other("missing mangaDataJson script".to_owned()))?;
    let marker = CATALOG_MARKER
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid catalog regex".to_owned()))?;
    let matched = marker
        .find(&script)
        .ok_or_else(|| SourceError::Other("missing mangaDataJson marker".to_owned()))?;
    let start = matched.end();
    let end = script[start..]
        .find("]\";")
        .map(|offset| start + offset)
        .ok_or_else(|| SourceError::Other("unterminated mangaDataJson".to_owned()))?;
    let json_literal = format!("\"{}]\"", &script[start..end]);
    let decoded: String = serde_json::from_str(&json_literal)
        .map_err(|error| SourceError::Other(format!("invalid catalog string: {error}")))?;
    serde_json::from_str(&decoded)
        .map_err(|error| SourceError::Other(format!("invalid catalog json: {error}")))
}

fn resolve_url(base: &str, relative: &str) -> String {
    if relative.is_empty() {
        return String::new();
    }
    Url::parse(base)
        .and_then(|base_url| base_url.join(relative))
        .map_or_else(|_| relative.to_owned(), String::from)
}

fn without_domain(base: &str, element: ElementRef<'_>) -> String {
    let Some(href) = element.attr("href") else {
        return String::new();
    };
    let resolved = resolve_url(base, href);
    Url::parse(&resolved).map_or(resolved, |url| {
        let mut out = url.path().to_owned();
        if let Some(query) = url.query() {
            out.push('?');
            out.push_str(query);
        }
        if let Some(fragment) = url.fragment() {
            out.push('#');
            out.push_str(fragment);
        }
        out
    })
}

fn selected_genre(filters: &[FilterChange]) -> Option<&'static str> {
    let state = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|index| usize::try_from(index).ok())
        .unwrap_or(0);
    if state == 0 {
        None
    } else {
        GENRE_VALUES.get(state).copied()
    }
}

impl ShonenSemanal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "El Shonen Semanal".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("El Shonen Semanal ({})", lang.to_uppercase()),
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

    fn get_request(url: String) -> Request {
        Request::get(url).header("User-Agent", USER_AGENT)
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Self::get_request(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn catalog(&self) -> Result<Vec<MangaDto>, SourceError> {
        let doc = self.get_doc(HOME_URL.to_owned()).await?;
        extract_catalog(&doc)
    }

    async fn fetch_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let slug = manga.url.rsplit('/').next().unwrap_or_default();
        self.catalog()
            .await?
            .into_iter()
            .find(|entry| entry.slug == slug)
            .map(MangaDto::into_manga)
            .ok_or_else(|| SourceError::Other(MISSING_MANGA.to_owned()))
    }

    async fn fetch_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let page_url = Self::manga_url(manga);
        let doc = self.get_doc(page_url.clone()).await?;
        let sel = selector("a.manga-chapter-card")?;
        let mut chapters: Vec<SChapter> = doc
            .select(&sel)
            .map(|card| {
                let chapter = card.attr("data-chapter").unwrap_or_default();
                let title = card.attr("data-title").unwrap_or_default();
                let chapter_number = card
                    .attr("data-sort-order")
                    .and_then(|value| value.parse::<f32>().ok())
                    .unwrap_or(-1.0);
                SChapter {
                    url: without_domain(&page_url, card),
                    name: format!("{chapter} {title}"),
                    number: card
                        .attr("data-sort-order")
                        .and_then(|v| v.parse::<f64>().ok())
                        .map(ext_common::metadata::chapter_number_string),
                    chapter_number,
                    scanlator: None,
                    date_upload: 0,
                    memo: Map::new(),
                    ..Default::default()
                }
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::get_request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(SITE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("manga") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied() else {
            return Ok(None);
        };
        let stub = SManga {
            url: format!("/manga/{slug}"),
            ..SManga::default()
        };
        self.fetch_manga_details(&stub).await.map(Some)
    }
}

#[async_trait]
impl Source for ShonenSemanal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Género".to_owned(),
            values: GENRE_VALUES.iter().map(|&v| v.to_owned()).collect(),
            default: 0,
        }])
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
        let mangas = self
            .catalog()
            .await?
            .into_iter()
            .map(MangaDto::into_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let doc = self.get_doc(HOME_URL.to_owned()).await?;
        let entries: HashMap<String, MangaDto> = extract_catalog(&doc)?
            .into_iter()
            .map(|entry| (entry.slug.clone(), entry))
            .collect();
        let card_sel = selector("#latestCarousel .carousel-item[data-manga-slug]")?;
        let mangas = doc
            .select(&card_sel)
            .filter_map(|card| card.attr("data-manga-slug"))
            .filter_map(|slug| entries.get(slug).cloned())
            .map(MangaDto::into_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(manga) = self.manga_by_url(&parsed).await?
        {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let genre = selected_genre(filters);
        let search = query.trim().to_lowercase();
        let mangas = self
            .catalog()
            .await?
            .into_iter()
            .filter(|entry| genre.is_none_or(|selected| entry.genre_name == selected))
            .filter(|entry| search.is_empty() || entry.name.to_lowercase().contains(&search))
            .map(MangaDto::into_manga)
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
        let manga = if fetch_details {
            self.fetch_manga_details(&manga).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&manga).await?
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let response = self
            .net
            .send(Self::get_request(chapter_url.clone()))
            .await?;
        if let Some(location) = response.header("location") {
            let target = Url::parse(&chapter_url).and_then(|base| base.join(location));
            if target
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .as_deref()
                != Some(SITE_HOST)
            {
                return Err(SourceError::Other(EXTERNAL_CHAPTER.to_owned()));
            }
            return Ok(Vec::new());
        }
        if let Ok(final_url) = Url::parse(&response.url)
            && final_url.host_str() != Some(SITE_HOST)
        {
            return Err(SourceError::Other(EXTERNAL_CHAPTER.to_owned()));
        }
        let response = response.success()?;
        let page_base = if response.url.is_empty() {
            chapter_url
        } else {
            response.url.clone()
        };
        let doc = Html::parse_document(&response.text());
        let img_sel = selector("img.page-img")?;
        let images: Vec<String> = doc
            .select(&img_sel)
            .map(|img| resolve_url(&page_base, img.attr("data-src").unwrap_or_default()))
            .collect();
        let reader_sel = selector("#chapter-reader[data-chapter]")?;
        let music = doc
            .select(&reader_sel)
            .next()
            .and_then(|el| el.attr("data-chapter"))
            .and_then(|raw| serde_json::from_str::<ReaderChapterDto>(raw).ok())
            .map(|dto| dto.track_per_page(images.len()));
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: music
                    .as_ref()
                    .and_then(|tracks| tracks.get(index).cloned())
                    .flatten(),
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

    async fn fetch_music(&self, page: &Page) -> Result<Fetched, SourceError> {
        let url = page
            .music_key
            .as_deref()
            .filter(|u| !u.is_empty())
            .ok_or(SourceError::NotFound)?;
        self.fetch_to_file(url).await
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(parse_shonen_slug(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let slug = parse_shonen_slug(url).ok_or(SourceError::NotFound)?;
        let manga = self
            .catalog()
            .await?
            .into_iter()
            .find(|entry| entry.slug == slug)
            .map(MangaDto::into_manga)
            .ok_or_else(|| SourceError::Other(MISSING_MANGA.to_owned()))?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}

fn parse_shonen_slug(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    if parsed.host_str() != Some(SITE_HOST) {
        return None;
    }
    let mut segments = parsed.path_segments()?;
    if segments.next() != Some("manga") {
        return None;
    }
    let slug = segments.next()?;
    (!slug.is_empty()).then(|| slug.to_owned())
}

#[cfg(test)]
mod tachiyomix_17_tests {
    use super::*;

    #[test]
    fn maps_shonensemanal_ost_transitions_per_page() {
        let dto = ReaderChapterDto {
            osts: vec![
                OstDto {
                    id: 1,
                    src: "https://cdn.example/track1.mp3".to_owned(),
                },
                OstDto {
                    id: 2,
                    src: "https://cdn.example/track2.mp3".to_owned(),
                },
            ],
            ost_transitions: vec![
                OstTransitionDto {
                    page: 1,
                    progress: 0.0,
                    page_end: Some(3),
                    progress_end: Some(0.0),
                    to: 1,
                },
                OstTransitionDto {
                    page: 3,
                    progress: 0.0,
                    page_end: None,
                    progress_end: None,
                    to: 2,
                },
            ],
        };
        assert_eq!(
            dto.track_per_page(4),
            vec![
                Some("https://cdn.example/track1.mp3".to_owned()),
                Some("https://cdn.example/track1.mp3".to_owned()),
                Some("https://cdn.example/track2.mp3".to_owned()),
                Some("https://cdn.example/track2.mp3".to_owned()),
            ]
        );
        assert_eq!(
            parse_shonen_slug("https://mangas.shonensemanal.cc/manga/demo-slug"),
            Some("demo-slug".to_owned())
        );
        assert_eq!(parse_shonen_slug("https://example.com/manga/demo"), None);
    }
}
