#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response, nextjs};
use scraper::Html;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterImagesDto, ChapterListDto};
use crate::parse::{comic_id_from_scripts, flatten_chunks, memo_map, parse_details, parse_listing};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://toonz.to";
const SITE_HOST: &str = "toonz.to";
const SOURCE_ID: i64 = 225_310_046_014_902_430;
const CATALOG_PATH: &str = "comics";
const CATALOG_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;
const GENRE_POSITION: i32 = 3;
const CATALOG_OPTIONS: &[(&str, &str)] = &[
    ("All", "comics"),
    ("Manhwa", "manhwa/browse"),
    ("Manga", "manga/browse"),
];
const SORT_OPTIONS: &[(&str, &str)] = &[("Popular", "popular"), ("Latest updates", "latest")];
const GENRE_OPTIONS: &[(&str, &str)] = &[("None", "")];
const TOONZ_TYPES: &[&str] = &["manhwa", "manhua", "manga", "western"];

pub struct Toonz {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
}

impl Toonz {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Toonz".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Toonz ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn fetch_html(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.send(Request::get(url)).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn manga_list(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let (mut doc, base) = self.fetch_html(url.as_str()).await?;
        flatten_chunks(&mut doc)?;
        parse_listing(&doc, &base, page, manga_path)
    }

    async fn fetch_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.fetch_html(&format!("{BASE_URL}{}", manga.url)).await?;
        let known = manga
            .memo
            .get("comicId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let comic_id = match known {
            Some(id) => id,
            None => comic_id_from_scripts(&doc)?.ok_or_else(|| {
                SourceError::Other(format!(
                    "Could not find comic ID for {}",
                    manga.title.clone().unwrap_or_default()
                ))
            })?,
        };
        let details = parse_details(&doc, &base)?;
        let genre = (!details.genres.is_empty()).then(|| details.genres.join(", "));
        Ok(SManga {
            title: details.title.or_else(|| manga.title.clone()),
            thumbnail_url: details
                .thumbnail_url
                .or_else(|| manga.thumbnail_url.clone()),
            description: details.description,
            author: details.author.clone(),
            artist: details.author,
            genre,
            status: details.status,
            initialized: true,
            memo: memo_map(&comic_id),
            ..manga.clone()
        })
    }

    async fn fetch_chapters(
        &self,
        manga: &SManga,
        comic_id: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let list: ChapterListDto = self
            .get_json(&format!("{BASE_URL}/api/comics/{comic_id}/chapters"))
            .await?;
        Ok(list
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&manga.url))
            .collect())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(SITE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let Some(kind) = segments.first().copied() else {
            return Ok(None);
        };
        if !TOONZ_TYPES.contains(&kind) {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: manga_path(kind, slug),
            ..SManga::default()
        };
        Ok(Some(self.fetch_manga_details(&manga).await?))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}

fn manga_path(kind: &str, slug: &str) -> String {
    match kind {
        "manhua" => format!("/manhwa/{slug}"),
        "comic" => format!("/adult/{slug}"),
        _ => format!("/{kind}/{slug}"),
    }
}

fn chapter_url(chapter: &SChapter) -> String {
    let manga_url = chapter
        .memo
        .get("mangaUrl")
        .and_then(Value::as_str)
        .unwrap_or_default();
    format!("{BASE_URL}{manga_url}/chapter/{}", chapter.url)
}

fn site_url(path: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
        .extend(path);
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
    }
    Ok(url)
}

fn listing_url(path: &str, sort: &str, page: i32) -> Result<Url, SourceError> {
    let segments: Vec<&str> = path.split('/').collect();
    site_url(
        &segments,
        &[("sort", sort.to_owned()), ("page", page.to_string())],
    )
}

fn absolute_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn selected(
    filters: &[FilterChange],
    position: i32,
    options: &[(&'static str, &'static str)],
    default: usize,
) -> &'static str {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default);
    options.get(index).map_or("", |(_, value)| *value)
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn filter_list() -> Vec<Filter> {
    vec![
        select_filter("Catalog", CATALOG_OPTIONS),
        select_filter("Sort", SORT_OPTIONS),
        Filter::Separator {
            name: String::new(),
        },
        select_filter("Genre", GENRE_OPTIONS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

#[async_trait]
impl Source for Toonz {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(&listing_url(CATALOG_PATH, "popular", page)?, page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(&listing_url(CATALOG_PATH, "latest", page)?, page)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            let mangas = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: mangas.into_iter().collect(),
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let url = site_url(
                &["search"],
                &[("q", query.trim().to_owned()), ("page", page.to_string())],
            )?;
            return self.manga_list(&url, page).await;
        }
        let sort = selected(filters, SORT_POSITION, SORT_OPTIONS, 0);
        let genre = selected(filters, GENRE_POSITION, GENRE_OPTIONS, 0);
        if !genre.is_empty() {
            let url = listing_url(&format!("genre/{genre}"), sort, page)?;
            return self.manga_list(&url, page).await;
        }
        let catalog = selected(filters, CATALOG_POSITION, CATALOG_OPTIONS, 0);
        self.manga_list(&listing_url(catalog, sort, page)?, page)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let known = manga
            .memo
            .get("comicId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let resolved = match &known {
            Some(_) => None,
            None => Some(self.fetch_manga_details(&manga).await?),
        };
        let updated = match &resolved {
            Some(details) => details.clone(),
            None if fetch_details => self.fetch_manga_details(&manga).await?,
            None => manga.clone(),
        };
        let updated_chapters = if fetch_chapters {
            let comic_id = known
                .or_else(|| {
                    resolved
                        .as_ref()
                        .and_then(|details| details.memo.get("comicId"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .ok_or_else(|| SourceError::Other("missing comic id".to_owned()))?;
            self.fetch_chapters(&manga, &comic_id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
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
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .send(Request::get(chapter_url(chapter)).header("rsc", "1"))
            .await?;
        let images = nextjs::extract_optional::<ChapterImagesDto, _>(
            response.header("content-type").unwrap_or_default(),
            &response.body,
            |value| value.get("images").is_some_and(Value::is_array),
        )?;
        Ok(images
            .map_or_default(|images| images.images)
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{BASE_URL}/uploads/{}",
                    image.filename.strip_prefix('/').unwrap_or(&image.filename)
                )),
            })
            .collect())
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
