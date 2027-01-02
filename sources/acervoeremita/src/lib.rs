mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, SortSelection, Source, SourceError, SourceInfo, TriState,
    UpdateStrategy,
};
use ext_common::metadata::chapter_number_string;
use ext_common::nextjs;
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, parse_selector, whole_text};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 7_769_570_061_083_458_124;
const BASE_URL: &str = "https://acervoeremita.com";
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";
const SORT_OPTIONS: &[(&str, &str)] = &[("Relevância", "relevance"), ("Lançamento", "release")];

#[derive(Deserialize)]
struct ExploreDto {
    categories: Vec<CategoryDto>,
    works: Vec<WorkDto>,
    pagination: WorkPaginationDto,
}

#[derive(Clone, Deserialize)]
struct CategoryDto {
    name: String,
    slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkDto {
    title: String,
    slug: String,
    cover_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkPaginationDto {
    has_next: bool,
}

#[derive(Deserialize)]
struct ChapterListDto {
    chapters: Vec<ChapterDto>,
    pagination: ChapterPaginationDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    chapter_id: i64,
    chapter_number: String,
    name: String,
    released_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterPaginationDto {
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct ReaderDto {
    pages: Vec<ImageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageDto {
    image_url: String,
}

pub struct AcervoEremita {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    categories: Mutex<Option<Vec<CategoryDto>>>,
}

impl AcervoEremita {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "AcervoEremita".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AcervoEremita ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            categories: Mutex::new(None),
        }
    }

    async fn fetch_explore(
        &self,
        page: i32,
        query: &str,
        sort: Option<(usize, bool)>,
        category_states: &[(usize, TriState)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/explore"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                pairs.append_pair("q", trimmed);
            }
            if let Some((index, ascending)) = sort {
                let (_, param) = SORT_OPTIONS
                    .get(index)
                    .copied()
                    .unwrap_or(("Relevância", "relevance"));
                pairs.append_pair("sort", param);
                pairs.append_pair("dir", if ascending { "asc" } else { "desc" });
            }
            if !category_states.is_empty()
                && let Some(categories) = self.cached_categories()
            {
                for &(pos, state) in category_states {
                    if let Some(category) = categories.get(pos) {
                        match state {
                            TriState::Include => {
                                pairs.append_pair("categories", &category.slug);
                            }
                            TriState::Exclude => {
                                pairs.append_pair("excluded_categories", &category.slug);
                            }
                            TriState::Ignore => {}
                        }
                    }
                }
            }
        }

        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let content_type = header_value(&response.headers, "content-type").unwrap_or("text/html");
        let data: ExploreDto = nextjs::extract(content_type, &response.body, |value| {
            value.get("works").is_some()
                && value.get("pagination").is_some()
                && value.get("categories").is_some()
        })?;
        let mangas = data
            .works
            .into_iter()
            .map(|work| SManga {
                url: work.slug,
                title: Some(work.title),
                thumbnail_url: work.cover_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: data.pagination.has_next,
        })
    }

    fn cached_categories(&self) -> Option<Vec<CategoryDto>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_categories(&self) -> Result<Vec<CategoryDto>, SourceError> {
        if let Some(cached) = self.cached_categories() {
            return Ok(cached);
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/explore")))
            .await?
            .success()?;
        let content_type = header_value(&response.headers, "content-type").unwrap_or("text/html");
        let data: ExploreDto = nextjs::extract(content_type, &response.body, |value| {
            value.get("categories").is_some() && value.get("works").is_some()
        })?;
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(data.categories.clone());
        }
        Ok(data.categories)
    }

    fn build_filters(categories: Option<&[CategoryDto]>) -> Vec<Filter> {
        let mut filters = vec![Filter::Sort {
            name: "Ordenar por".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        }];
        if let Some(categories) = categories {
            filters.push(Filter::Group {
                name: "Categorias".to_owned(),
                filters: categories
                    .iter()
                    .map(|category| Filter::TriState {
                        name: category.name.clone(),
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

    async fn get_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let url = format!("{BASE_URL}/work/{}", manga_slug(manga));
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;

        let title = document
            .select(&parse_selector("h1")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing h1 title".to_owned()))?;
        let thumbnail_url = document
            .select(&parse_selector("img[data-component$=__hero__cover]")?)
            .next()
            .map(|element| abs_url(&base, element, "src"))
            .filter(|url| !url.is_empty());
        let description = document
            .select(&parse_selector("[data-component$=__hero__description]")?)
            .next()
            .map(|element| whole_text(element).trim().to_owned())
            .filter(|text| !text.is_empty());
        let genres: Vec<String> = document
            .select(&parse_selector("[data-component*=__hero__category__]")?)
            .map(jsoup_text)
            .collect();
        let views = document
            .select(&parse_selector("[data-component$=__hero__stats__views]")?)
            .next()
            .and_then(|element| {
                let text = jsoup_text(element).replace("mil", "K").replace("mi", "M");
                let compact: String = text
                    .split_whitespace()
                    .take_while(|part| {
                        !part.eq_ignore_ascii_case("views") && !part.eq_ignore_ascii_case("view")
                    })
                    .collect();
                parse_count(&compact)
            });

        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url,
            description,
            genres,
            stats: MangaStats {
                views,
                ..MangaStats::default()
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: manga.memo.clone(),
            ..SManga::default()
        })
    }

    async fn get_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut url = Url::parse(&format!("{BASE_URL}/api/work/chapters"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("workSlug", slug);
                pairs.append_pair("limit", "80");
                pairs.append_pair("order", "desc");
                if let Some(cursor_val) = &cursor {
                    pairs.append_pair("cursor", cursor_val);
                }
            }
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let data: ChapterListDto = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            for item in data.chapters {
                let number_f64 = item
                    .chapter_number
                    .parse::<f64>()
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                let chapter_number = item.chapter_number.parse::<f32>().unwrap_or(-1.0);
                let mut memo = Map::new();
                memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
                chapters.push(SChapter {
                    url: item.chapter_id.to_string(),
                    name: item.name,
                    chapter_number,
                    number: Some(chapter_number_string(number_f64)),
                    date_upload: item
                        .released_at
                        .as_deref()
                        .and_then(parse_iso_instant)
                        .unwrap_or(0),
                    memo,
                    ..SChapter::default()
                });
            }
            cursor = data.pagination.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(chapters)
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first().copied() != Some("work") {
            return Ok(None);
        }
        let Some(slug) = segments
            .get(1)
            .copied()
            .filter(|segment| !segment.is_empty())
        else {
            return Ok(None);
        };
        let stub = SManga {
            url: slug.to_owned(),
            title: Some(String::new()),
            ..SManga::default()
        };
        Ok(Some(self.get_details(&stub).await?))
    }
}

fn manga_slug(manga: &SManga) -> &str {
    manga
        .memo
        .get("slug")
        .and_then(Value::as_str)
        .unwrap_or(&manga.url)
}

fn chapter_web_url(chapter: &SChapter) -> String {
    let slug = chapter
        .memo
        .get("slug")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let num = chapter
        .number
        .as_deref()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or_else(|| f64::from(chapter.chapter_number));
    let formatted = format_kotlin_double(num);
    format!("{BASE_URL}/work/{slug}/read?chapter={formatted}&page=1")
}

fn format_kotlin_double(value: f64) -> String {
    #[expect(
        clippy::float_cmp,
        reason = "checking whether a finite f64 has an exact integer value for Kotlin Double.toString parity"
    )]
    let is_whole = value.is_finite() && value == value.trunc();
    if is_whole {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn parse_iso_instant(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn parse_count(raw: &str) -> Option<i64> {
    let cleaned: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '.' || *ch == ',')
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let upper = cleaned.to_ascii_uppercase();
    let (num_str, multiplier) = if let Some(prefix) = upper.strip_suffix('K') {
        (prefix, 1_000.0)
    } else if let Some(prefix) = upper.strip_suffix('M') {
        (prefix, 1_000_000.0)
    } else if let Some(prefix) = upper.strip_suffix('B') {
        (prefix, 1_000_000_000.0)
    } else {
        (upper.as_str(), 1.0)
    };
    let normalized = if num_str.contains(',') && !num_str.contains('.') {
        num_str.replace(',', ".")
    } else {
        num_str.replace(',', "")
    };
    let value = normalized.parse::<f64>().ok()?;
    let scaled = (value * multiplier).round();
    if !scaled.is_finite() || scaled < 0.0 {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled is a finite non-negative rounded count"
    )]
    Some(scaled as i64)
}

#[async_trait]
impl Source for AcervoEremita {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_explore(page, "", None, &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_explore(page, "", Some((1, false)), &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state.as_ref())
            .map_or((0, false), |selection| {
                (
                    usize::try_from(selection.index).unwrap_or(0),
                    selection.ascending,
                )
            });
        let category_states: Vec<(usize, TriState)> = filters
            .iter()
            .filter(|change| change.position == 1)
            .filter_map(|change| change.group_change.as_deref())
            .filter_map(|item| {
                let pos = usize::try_from(item.position).ok()?;
                item.tri_state.map(|state| (pos, state))
            })
            .collect();
        self.fetch_explore(page, query, Some(sort), &category_states)
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(Self::build_filters(Some(&categories)));
        }
        let filters = Self::build_filters(None);
        let _preload = self.load_categories().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga).to_owned();
        let updated_manga = if fetch_details {
            self.get_details(&manga).await?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapters(&slug).await?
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
            manga.map(|manga| format!("{BASE_URL}/work/{}", manga_slug(manga))),
            chapters
                .iter()
                .map(|chapter| Some(chapter_web_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = chapter_web_url(chapter);
        let base_url =
            Url::parse(&chapter_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self.net.send(Request::get(&chapter_url)).await?.success()?;
        let content_type = header_value(&response.headers, "content-type").unwrap_or("text/html");
        let reader: ReaderDto = nextjs::extract(content_type, &response.body, |value| {
            value.get("pages").is_some()
        })?;
        let mut pages = Vec::with_capacity(reader.pages.len());
        for (index, page) in reader.pages.into_iter().enumerate() {
            let resolved = base_url
                .join(&page.image_url)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(resolved.into()),
                music_key: None,
            });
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
