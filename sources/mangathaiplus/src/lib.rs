mod dto;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{GenreDto, ImageDto, IndexDto, MangaDto};
use crate::parse::{
    MANGA_SLUG, abs_url, clean_text, parse_card, parse_chapter_list, parse_manga_details,
    parse_selector, slug_from_path,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 1_411_025_808_249_844_993;
const BASE_URL: &str = "https://mangathaiplus.com";
const IMAGE_URL: &str = "https://img.mangathaiplus.com";
const PAGE_SIZE: usize = 60;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const TYPES: &[&str] = &["ทั้งหมด", "มังงะญี่ปุ่น", "มังงะเกาหลี", "มังงะจีน", "เว็บตูน"];

const STATUSES: &[&str] = &["ทั้งหมด", "รอตอนถัดไป", "จบแล้ว"];

pub struct MangaThaiPlus {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl MangaThaiPlus {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaThaiPlus".to_owned(),
                lang: "th".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "MangaThaiPlus (TH)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            genres: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let html = String::from_utf8_lossy(&response.body).into_owned();
        let base = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&html), base))
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(cached) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let (document, _) = self.get_document(&format!("{BASE_URL}/genres/")).await?;
        let link_sel = parse_selector(".genre-list a")?;
        let th_sel = parse_selector(".g-th")?;
        let mut genres = Vec::new();
        for link in document.select(&link_sel) {
            if let (Some(th), Some(href)) = (link.select(&th_sel).next(), link.attr("href")) {
                genres.push(GenreDto {
                    name: clean_text(th),
                    slug: slug_from_path(href),
                });
            }
        }
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn build_filters(genres: Option<&[GenreDto]>) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Select {
                name: "ประเภท".to_owned(),
                values: TYPES.iter().map(|s| (*s).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "สถานะ".to_owned(),
                values: STATUSES.iter().map(|s| (*s).to_owned()).collect(),
                default: 0,
            },
        ];
        if let Some(list) = genres {
            filters.push(Filter::Group {
                name: "แนว".to_owned(),
                filters: list
                    .iter()
                    .map(|genre| Filter::TriState {
                        name: genre.name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
        } else {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    fn accepts_filters(
        manga: &MangaDto,
        type_state: i32,
        status_state: i32,
        genres: &[GenreDto],
        genre_states: &[TriState],
    ) -> bool {
        let type_ok = match type_state {
            1 => manga.kind == "manga",
            2 => manga.kind == "manhwa",
            3 => manga.kind == "manhua",
            4 => manga.is_colored,
            _ => true,
        };
        if !type_ok {
            return false;
        }
        let status_ok = match status_state {
            1 => manga.status == "ongoing",
            2 => manga.status == "completed",
            _ => true,
        };
        if !status_ok {
            return false;
        }
        for (genre, state) in genres.iter().zip(genre_states) {
            match state {
                TriState::Include => {
                    if !manga.genres.contains(&genre.slug) {
                        return false;
                    }
                }
                TriState::Exclude => {
                    if manga.genres.contains(&genre.slug) {
                        return false;
                    }
                }
                TriState::Ignore => {}
            }
        }
        true
    }
}

#[async_trait]
impl Source for MangaThaiPlus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let initial = Self::build_filters(None);
        let _preload = self.load_genres().await;
        Ok(initial)
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        let card_sel = parse_selector("article.pr-card")?;
        let mangas = document
            .select(&card_sel)
            .map(|card| parse_card(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let path = if page == 1 {
            String::new()
        } else {
            format!("page/{page}/")
        };
        let (document, base) = self
            .get_document(&format!("{BASE_URL}/series/{path}"))
            .await?;
        let card_sel = parse_selector("article.card")?;
        let next_sel = parse_selector(".pagination a[rel=next]")?;
        let mangas = document
            .select(&card_sel)
            .map(|card| parse_card(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        let has_next_page = document.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/search-index.json")))
            .await?
            .success()?;
        let index: IndexDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;

        let type_state = filters
            .iter()
            .rev()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let status_state = filters
            .iter()
            .rev()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .unwrap_or(0);

        let has_genre_changes = filters.iter().any(|change| change.position == 2);
        let genres = if has_genre_changes {
            self.load_genres().await.unwrap_or_default()
        } else {
            self.genres
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
                .unwrap_or_default()
        };
        let mut genre_states = vec![TriState::Ignore; genres.len()];
        for change in filters {
            if change.position == 2
                && let Some(inner) = change.group_change.as_deref()
                && let Ok(idx) = usize::try_from(inner.position)
                && let Some(slot) = genre_states.get_mut(idx)
                && let Some(tri) = inner.tri_state
            {
                *slot = tri;
            }
        }

        let words: Vec<String> = query.split(' ').map(str::to_lowercase).collect();
        let matched: Vec<&MangaDto> = index
            .mangas
            .iter()
            .filter(|manga| {
                manga.matches(&words)
                    && Self::accepts_filters(
                        manga,
                        type_state,
                        status_state,
                        &genres,
                        &genre_states,
                    )
            })
            .collect();

        let page_idx = usize::try_from(page.saturating_sub(1)).unwrap_or(0);
        let offset = page_idx.saturating_mul(PAGE_SIZE);
        let mangas = matched
            .iter()
            .skip(offset)
            .take(PAGE_SIZE)
            .map(|manga| manga.to_smanga(IMAGE_URL))
            .collect();
        let has_next_page = matched.len() > offset.saturating_add(PAGE_SIZE);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/series/{}/", manga.url);
        let (document, base) = self.get_document(&url).await?;
        let updated_manga = if fetch_details {
            parse_manga_details(&document, &base, &manga.url)?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            parse_chapter_list(&document, &manga.url)?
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
            manga.map(|item| format!("{BASE_URL}/series/{}/", item.url)),
            chapters
                .iter()
                .map(|chapter| {
                    chapter
                        .memo
                        .get(MANGA_SLUG)
                        .and_then(serde_json::Value::as_str)
                        .map(|slug| format!("{BASE_URL}/series/{slug}/{}/", chapter.url))
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter
            .memo
            .get(MANGA_SLUG)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing mangaSlug in memo".to_owned()))?;
        let url = format!("{BASE_URL}/series/{slug}/{}/", chapter.url);
        let (document, base) = self.get_document(&url).await?;
        let reader_sel = parse_selector(".reader")?;
        let reader = document
            .select(&reader_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing .reader".to_owned()))?;
        let img_sel = parse_selector(".reader-frame img")?;
        let mut images: Vec<String> = reader
            .select(&img_sel)
            .filter_map(|img| img.attr("src").and_then(|src| abs_url(&base, src)))
            .collect();
        let script_sel = parse_selector("script[data-reader-pages]")?;
        if let Some(script) = reader.select(&script_sel).next() {
            let data: String = script.text().collect();
            let extra: Vec<ImageDto> = serde_json::from_str(&data)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            images.extend(extra.into_iter().map(|img| img.src));
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("mangathaiplus.com") {
            return Ok(false);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next();
        Ok(first == Some("series") && second.is_some_and(|seg| seg.ends_with("-th")))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("mangathaiplus.com") {
            return Err(SourceError::NotFound);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        if segments.next() != Some("series") {
            return Err(SourceError::NotFound);
        }
        let Some(slug) = segments.next().filter(|seg| seg.ends_with("-th")) else {
            return Err(SourceError::NotFound);
        };
        let stub = SManga {
            url: slug.to_owned(),
            title: Some(String::new()),
            ..Default::default()
        };
        let updated = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: updated.manga,
            chapter: None,
        })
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
