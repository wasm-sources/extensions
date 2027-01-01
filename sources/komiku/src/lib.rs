#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::escape_markdown;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use regex::Regex;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://komiku.to";
const API_URL: &str = "https://komiku.to/api";
const SOURCE_ID: i64 = 4_838_485_846_640_015_979;

const SORTS: &[(&str, &str)] = &[
    ("Chapter Terbaru", "latest"),
    ("Komik Terbaru", "new"),
    ("Populer", "popular"),
    ("Sedang Tren", "trending"),
    ("A-Z", "title"),
];

static CHAPTER_URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex is valid")]
    Regex::new(r"^/(.+)-chapter-0*(\d+)(?:-(\d+))?/?$").expect("chapter url regex")
});

#[derive(Deserialize)]
struct ComicListDto {
    items: Vec<ComicDto>,
    page: i32,
    #[serde(rename = "per_page")]
    per_page: i32,
    total: i32,
}

impl ComicListDto {
    const fn has_next_page(&self) -> bool {
        self.page.saturating_mul(self.per_page) < self.total
    }
}

#[derive(Deserialize)]
struct ComicResponseDto {
    comic: ComicDto,
}

#[derive(Deserialize)]
struct ComicDto {
    slug: String,
    title: String,
    #[serde(default)]
    thumbnail: Option<ThumbnailDto>,
    #[serde(default)]
    status: Option<TermDto>,
    #[serde(default, rename = "type")]
    kind: Option<TermDto>,
    #[serde(default)]
    genres: Vec<TermDto>,
    #[serde(default, rename = "alt_titles")]
    alt_titles: Vec<String>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    stats: Option<StatsDto>,
}

impl ComicDto {
    fn to_smanga(&self) -> SManga {
        let mut genre_list: Vec<String> = self
            .kind
            .as_ref()
            .map(|t| t.name.clone())
            .into_iter()
            .collect();
        genre_list.extend(self.genres.iter().map(|g| g.name.clone()));
        let genre = (!genre_list.is_empty()).then(|| genre_list.join(", "));
        let title_trimmed = self.title.trim();
        let mut alt_titles = Vec::new();
        for alt in &self.alt_titles {
            let trimmed = alt.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !alt_titles
                    .iter()
                    .any(|existing: &String| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
        let rating = self.stats.as_ref().and_then(|st| {
            st.rating_avg
                .and_then(|avg| rating_from_scale(avg, 5.0, st.rating_count))
        });
        let stats = self.stats.as_ref().map_or_default(|st| MangaStats {
            views: st.views_total,
            likes: None,
            followers: st.bookmarks_count,
        });
        SManga {
            url: format!("/manga/{}/", self.slug),
            title: Some(self.title.clone()),
            alt_titles,
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .and_then(|t| t.variants.values().next().cloned()),
            status: match self.status.as_ref().map(|s| s.slug.as_str()) {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                _ => 0,
            },
            original_language: self
                .kind
                .as_ref()
                .and_then(|t| comic_type_language(&t.slug))
                .map(str::to_owned),
            rating,
            description: self
                .synopsis
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(escape_markdown),
            genre,
            genres: genre_list,
            stats,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ThumbnailDto {
    #[serde(default)]
    variants: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct StatsDto {
    #[serde(default, rename = "views_total")]
    views_total: Option<i64>,
    #[serde(default, rename = "bookmarks_count")]
    bookmarks_count: Option<i64>,
    #[serde(default, rename = "rating_avg")]
    rating_avg: Option<f64>,
    #[serde(default, rename = "rating_count")]
    rating_count: Option<i32>,
}

#[derive(Deserialize, Clone)]
struct TermDto {
    name: String,
    slug: String,
    #[serde(default, rename = "object_count")]
    object_count: i32,
}

#[derive(Deserialize, Clone)]
struct TaxonomyDto {
    key: String,
    label: String,
    #[serde(default)]
    terms: Vec<TermDto>,
}

#[derive(Deserialize)]
struct ChapterListDto {
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    number: f64,
    slug: String,
    #[serde(default, rename = "published_at")]
    published_at: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, comic_slug: &str) -> SChapter {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.number as f32;
        let date_upload = self
            .published_at
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: format!("/{comic_slug}-{}/", self.slug.replace('.', "-")),
            name: format!(
                "Chapter {}",
                self.slug.strip_prefix("chapter-").unwrap_or(&self.slug)
            ),
            chapter_number,
            number: Some(chapter_number_string(self.number)),
            date_upload,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct PageListDto {
    #[serde(default)]
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    src: String,
}

fn slug_and_number(url: &str) -> Result<(String, String), SourceError> {
    let caps = CHAPTER_URL_RE
        .captures(url)
        .ok_or_else(|| SourceError::Other(format!("invalid chapter url: {url}")))?;
    let slug = caps.get(1).map_or("", |m| m.as_str()).to_owned();
    let whole = caps.get(2).map_or("", |m| m.as_str());
    let num = match caps.get(3).map(|m| m.as_str()).filter(|d| !d.is_empty()) {
        Some(dec) => format!("{whole}.{dec}"),
        None => whole.to_owned(),
    };
    Ok((slug, num))
}

pub struct Komiku {
    info: SourceInfo,
    net: Net,
    taxonomies: Mutex<Vec<TaxonomyDto>>,
}

impl Komiku {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Komiku".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Komiku ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            taxonomies: Mutex::new(Vec::new()),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Accept", "application/json"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_comic_list(
        &self,
        page: i32,
        path: &str,
        params: &[(String, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/{path}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in params {
                pairs.append_pair(k, v);
            }
            pairs.append_pair("page", &page.to_string());
        }
        let result: ComicListDto = self.get_json(url.as_str()).await?;
        Ok(MangasPage {
            mangas: result.items.iter().map(ComicDto::to_smanga).collect(),
            has_next_page: result.has_next_page(),
        })
    }

    async fn get_comic(&self, slug: &str) -> Result<ComicDto, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/comics"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push(slug);
        let resp: ComicResponseDto = self.get_json(url.as_str()).await?;
        Ok(resp.comic)
    }

    fn cached_taxonomies(&self) -> Vec<TaxonomyDto> {
        self.taxonomies.lock().map_or_default(|guard| guard.clone())
    }
}

#[async_trait]
impl Source for Komiku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.cached_taxonomies().is_empty()
            && let Ok(fetched) = self
                .get_json::<Vec<TaxonomyDto>>(&format!("{API_URL}/taxonomies"))
                .await
            && let Ok(mut guard) = self.taxonomies.lock()
        {
            *guard = fetched;
        }
        let mut out = vec![
            Filter::Header {
                name: "Filter diabaikan saat mencari judul".to_owned(),
            },
            Filter::Select {
                name: "Urutkan".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ];
        for tax in self.cached_taxonomies() {
            let filters: Vec<Filter> = tax
                .terms
                .into_iter()
                .filter(|t| t.object_count > 0)
                .map(|t| Filter::CheckBox {
                    name: t.name,
                    default: false,
                })
                .collect();
            out.push(Filter::Group {
                name: tax.label,
                filters,
            });
        }
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comic_list(page, "comics", &[("sort".to_owned(), "popular".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comic_list(page, "comics", &[("sort".to_owned(), "latest".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self
                .get_comic_list(page, "search", &[("q".to_owned(), query.to_owned())])
                .await;
        }
        let mut params = Vec::new();
        let sort_idx = filters
            .iter()
            .find(|c| c.position == 1)
            .and_then(|c| c.select_state)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(0);
        if let Some((_, sort_val)) = SORTS.get(sort_idx) {
            params.push(("sort".to_owned(), (*sort_val).to_owned()));
        }
        let taxonomies = self.cached_taxonomies();
        for (idx, tax) in taxonomies.iter().enumerate() {
            let pos = i32::try_from(idx + 2).unwrap_or(i32::MAX);
            let terms: Vec<&TermDto> = tax.terms.iter().filter(|t| t.object_count > 0).collect();
            let mut selected = Vec::new();
            for change in filters.iter().filter(|c| c.position == pos) {
                if let Some(sub) = change.group_change.as_deref()
                    && let Ok(sub_pos) = usize::try_from(sub.position)
                    && sub.check_box_state == Some(true)
                    && let Some(term) = terms.get(sub_pos)
                {
                    selected.push(term.slug.as_str());
                }
            }
            if !selected.is_empty() {
                params.push((tax.key.clone(), selected.join(",")));
            }
        }
        self.get_comic_list(page, "comics", &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .strip_prefix("/manga/")
            .unwrap_or(&manga.url)
            .trim_end_matches('/');
        let updated_manga = if fetch_details {
            let mut m = self.get_comic(slug).await?.to_smanga();
            m.initialized = true;
            m
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            let mut url = Url::parse(&format!("{API_URL}/comics"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
                .extend([slug, "chapters"]);
            let list: ChapterListDto = self.get_json(url.as_str()).await?;
            list.chapters
                .iter()
                .rev()
                .map(|c| c.to_schapter(slug))
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("komiku.to") {
            return Ok(false);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Ok(false);
        };
        Ok(segs.next() == Some("manga") && segs.next().is_some_and(|s| !s.is_empty()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        if parsed.host_str() != Some("komiku.to") {
            return Err(SourceError::NotFound);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Err(SourceError::NotFound);
        };
        if segs.next() != Some("manga") {
            return Err(SourceError::NotFound);
        }
        let Some(slug) = segs.next().filter(|s| !s.is_empty()) else {
            return Err(SourceError::NotFound);
        };
        let mut manga = self.get_comic(slug).await?.to_smanga();
        manga.initialized = true;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| format!("{BASE_URL}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| {
                slug_and_number(&c.url)
                    .ok()
                    .map(|(slug, num)| format!("{BASE_URL}/{slug}-chapter-{num}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, num) = slug_and_number(&chapter.url)?;
        let mut url = Url::parse(&format!("{API_URL}/comics"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .extend([slug.as_str(), "chapters", num.as_str(), "pages"]);
        let resp: PageListDto = self.get_json(url.as_str()).await?;
        Ok(resp
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, p)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(p.src),
                music_key: None,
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legacy_and_new_chapter_urls() {
        assert_eq!(
            slug_and_number("/one-piece-chapter-01-1/").expect("ok"),
            ("one-piece".to_owned(), "1.1".to_owned())
        );
        assert_eq!(
            slug_and_number("/solo-leveling-chapter-100/").expect("ok"),
            ("solo-leveling".to_owned(), "100".to_owned())
        );
    }
}
